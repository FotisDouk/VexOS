//! Kernel heap: a first-fit free-list allocator over every usable piece of RAM.
//!
//! * RAM below the program window (64 MiB) is used at its own address, as stage2 maps it. `init`
//!   adds it, before anything else needs the heap.
//! * All RAM from 64 MiB up, above 4 GiB too, is used through the RAM map (`paging::RAM_MAP` +
//!   the physical address), which every address space has and no program window hides. `add_ram`
//!   adds it once `paging::init` has made the map.
//!
//! The free list is sorted by address and adjacent free blocks are merged on free. Every block
//! address and size is a multiple of `BLOCK_ALIGN`, so splitting a block never leaves a fragment
//! too small to hold a `FreeBlock` header.
//!
//! A failed allocation through `Box`, `vec!` or a growing `Vec` panics the kernel. Anything whose
//! size comes from the user, a file, a picture or the screen size is allocated with `try_vec` or
//! `try_with_capacity` instead, which return `None`.

use crate::boot_info::BootInfo;
use crate::sync::SpinLock;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::mem::size_of;
use core::ptr;

const BLOCK_ALIGN: usize = 16;
const PAGE: u64 = 4096;
/// Smaller pieces of RAM are not worth a region.
const MIN_REGION: u64 = 64 * 1024;
/// Regions the heap keeps track of (for `mem`); more pieces of RAM than this are left out.
pub const MAX_REGIONS: usize = 32;
/// BootInfo, the memory map, page tables and the bounce buffer live below 1 MiB.
const LOW_MEMORY_END: u64 = 0x100000;

struct FreeBlock {
    size: usize,
    next: *mut FreeBlock,
}

const _: () = assert!(size_of::<FreeBlock>() <= BLOCK_ALIGN);

struct Heap {
    /// Dummy list head with size 0; `head.next` is the lowest free block.
    head: FreeBlock,
    /// (start, size) of each region, as the heap addresses it; unused ones have size 0.
    regions: [(usize, usize); MAX_REGIONS],
    used: usize,
}

// The raw pointers only ever point into the heap region, which the lock protects.
unsafe impl Send for Heap {}

#[derive(Clone, Copy)]
pub struct Stats {
    /// (physical start, size) of each region, lowest first; unused ones have size 0.
    pub regions: [(usize, usize); MAX_REGIONS],
    /// All regions together.
    pub size: usize,
    pub used: usize,
}

impl Stats {
    pub fn free(&self) -> usize {
        self.size - self.used
    }

    /// The regions there are.
    pub fn parts(&self) -> impl Iterator<Item = (usize, usize)> {
        self.regions.into_iter().filter(|&(_, size)| size > 0)
    }
}

impl Heap {
    const fn empty() -> Self {
        Self { head: FreeBlock { size: 0, next: ptr::null_mut() }, regions: [(0, 0); MAX_REGIONS], used: 0 }
    }

    /// Normalized size and alignment of an allocation.
    fn block_layout(layout: Layout) -> (usize, usize) {
        let size = layout.size().max(1).next_multiple_of(BLOCK_ALIGN);
        (size, layout.align().max(BLOCK_ALIGN))
    }

    /// Adds `[addr, addr + size)` to the free list, merging it with its neighbours.
    unsafe fn insert(&mut self, addr: usize, size: usize) {
        unsafe {
            let head: *mut FreeBlock = &mut self.head;
            let mut prev = head;
            while !(*prev).next.is_null() && ((*prev).next as usize) < addr {
                prev = (*prev).next;
            }
            let next = (*prev).next;
            debug_assert!(prev == head || prev as usize + (*prev).size <= addr, "double free");
            debug_assert!(next.is_null() || addr + size <= next as usize, "double free");

            let block = addr as *mut FreeBlock;
            block.write(FreeBlock { size, next });
            (*prev).next = block;

            if !next.is_null() && addr + size == next as usize {
                (*block).size += (*next).size;
                (*block).next = (*next).next;
            }
            if prev != head && prev as usize + (*prev).size == addr {
                (*prev).size += (*block).size;
                (*prev).next = (*block).next;
            }
        }
    }

    /// Adds a region of free memory at heap address `start`. False if there is no room to
    /// record it.
    unsafe fn add(&mut self, start: usize, size: usize) -> bool {
        let Some(slot) = self.regions.iter_mut().find(|r| r.1 == 0) else { return false };
        *slot = (start, size);
        unsafe { self.insert(start, size) };
        true
    }

    unsafe fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let (size, align) = Self::block_layout(layout);
        unsafe {
            let mut prev: *mut FreeBlock = &mut self.head;
            while !(*prev).next.is_null() {
                let block = (*prev).next;
                let block_start = block as usize;
                let block_end = block_start + (*block).size;
                let start = block_start.next_multiple_of(align);
                if let Some(end) = start.checked_add(size).filter(|&end| end <= block_end) {
                    (*prev).next = (*block).next;
                    if end < block_end {
                        self.insert(end, block_end - end);
                    }
                    if start > block_start {
                        self.insert(block_start, start - block_start);
                    }
                    self.used += size;
                    return start as *mut u8;
                }
                prev = block;
            }
        }
        ptr::null_mut()
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8, layout: Layout) {
        let (size, _) = Self::block_layout(layout);
        self.used -= size;
        unsafe { self.insert(ptr as usize, size) };
    }
}

pub struct KernelAllocator(SpinLock<Heap>);

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { self.0.lock().alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { self.0.lock().dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator(SpinLock::new(Heap::empty()));

extern "C" {
    static __kernel_end: u8;
}

/// The usable RAM in `[floor, ceiling)`, in whole pages, piece by piece.
fn pieces(info: &BootInfo, floor: u64, ceiling: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
    info.memory_map().iter().filter(|r| r.is_usable()).filter_map(move |r| {
        let start = r.base.max(floor).next_multiple_of(PAGE);
        let end = r.base.saturating_add(r.length).min(ceiling) / PAGE * PAGE;
        (end >= start + MIN_REGION).then_some((start, end))
    })
}

/// Gives the heap the usable RAM between the kernel image and the program window, at its own
/// addresses. Panics if there is none.
pub fn init(info: &BootInfo) {
    let kernel_end = (&raw const __kernel_end as u64).next_multiple_of(PAGE);
    let floor = kernel_end.max(LOW_MEMORY_END);
    let mut heap = ALLOCATOR.0.lock();
    assert!(heap.regions[0].1 == 0, "heap initialized twice");
    for (start, end) in pieces(info, floor, crate::program::PROGRAM_BASE) {
        unsafe { heap.add(start as usize, (end - start) as usize) };
    }
    assert!(heap.regions[0].1 > 0, "no usable memory region for the kernel heap");
}

/// Gives the heap all usable RAM from the program window up, through the RAM map. After
/// `paging::init`.
pub fn add_ram(info: &BootInfo) {
    let ceiling = crate::paging::ram_mapped();
    for (start, end) in pieces(info, crate::program::PROGRAM_BASE, ceiling) {
        let mut heap = ALLOCATOR.0.lock();
        if !unsafe { heap.add((crate::paging::RAM_MAP + start) as usize, (end - start) as usize) } {
            break;
        }
    }
}

pub fn stats() -> Stats {
    let heap = ALLOCATOR.0.lock();
    let mut regions = heap.regions.map(|(start, size)| (crate::paging::virt_to_phys(start as u64) as usize, size));
    regions.sort_unstable_by_key(|&(start, size)| (size == 0, start));
    Stats { regions, size: heap.regions.iter().map(|r| r.1).sum(), used: heap.used }
}

/// The largest free block, in bytes: the most one allocation can get. Large allocations whose
/// size comes from the user (pictures) check this first, or use `try_vec`.
pub fn largest_free() -> usize {
    let heap = ALLOCATOR.0.lock();
    let mut largest = 0;
    let mut block = heap.head.next;
    while !block.is_null() {
        unsafe {
            largest = largest.max((*block).size);
            block = (*block).next;
        }
    }
    largest
}

/// A vector of `len` copies of `value`, or `None` (never a panic) if the heap cannot hold it or
/// the size overflows. For every buffer whose size comes from outside the kernel's control.
pub fn try_vec<T: Clone>(len: usize, value: T) -> Option<Vec<T>> {
    let mut v = try_with_capacity(len)?;
    v.resize(len, value);
    Some(v)
}

/// An empty vector with room for exactly `capacity` elements, or `None` if the heap cannot hold
/// it. Pushing up to `capacity` elements never allocates again.
pub fn try_with_capacity<T>(capacity: usize) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(capacity).ok()?;
    Some(v)
}
