//! Address spaces: the kernel's, and one for each running program.
//!
//! * **Identity map.** Stage2's tables (PML4 at 0xA000) map the first 4 GiB onto themselves with
//!   2 MiB pages. The kernel image, low memory, devices and framebuffers are used through it.
//!   Every PML4 is in `.bss`, below 4 GiB, because the BIOS trampoline keeps CR3 in 32 bits; a
//!   BIOS call made for a program runs on the program's stack, under its tables.
//! * **The program window**, `[PROGRAM_BASE, window_end())`. Programs are assembled for
//!   `PROGRAM_BASE` (64 MiB). The window covers the RAM from there up to the first address that is
//!   not RAM (below 4 GiB), at least 16 MiB, and it is unmapped in the kernel's space. Each program
//!   gets its own space, a copy of the kernel's upper tables, where a page of the window gets a
//!   zeroed 4 KiB page from the heap the first time it is touched (`handle_fault`). So a program
//!   only uses the RAM it touches, and any number can run at once.
//! * **The RAM map.** Every usable RAM page is also mapped at `RAM_MAP` + its physical address
//!   (PML4 entry 1, shared by every space), RAM above 4 GiB included. The heap uses all RAM above
//!   64 MiB through it, so it never collides with a program window.

use crate::boot_info;
use crate::program::PROGRAM_BASE;
use crate::sync::SpinLock;
use crate::task::MAX_TASKS;
use alloc::alloc::{alloc_zeroed, dealloc, Layout};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const ENTRIES: usize = 512;
pub const PAGE: u64 = 4096;
const PAGE_2M: u64 = 2 * 1024 * 1024;
const GIB: u64 = 1 << 30;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const LARGE: u64 = 1 << 7;
/// Where the RAM map starts: PML4 entry 1.
pub const RAM_MAP: u64 = 512 * GIB;
/// One PDPT of the RAM map covers this much physical memory.
const RAM_MAP_SIZE: u64 = 512 * GIB;
/// The smallest program window, used even where there is no RAM at 64 MiB.
pub const MIN_WINDOW: u64 = 16 * 1024 * 1024;

type Table = [u64; ENTRIES];

#[repr(C, align(4096))]
struct Page(Table);

static mut RAM_PDPT: Page = Page([0; ENTRIES]);
/// The RAM map's tables for the first 4 GiB, so most machines need no heap for it.
static mut RAM_PDS: [Page; 4] = [const { Page([0; ENTRIES]) }; 4];
/// Each task's PML4 for a program, by task slot.
static mut PML4S: [Page; MAX_TASKS] = [const { Page([0; ENTRIES]) }; MAX_TASKS];

static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);
static WINDOW_END: AtomicU64 = AtomicU64::new(PROGRAM_BASE);
/// Physical memory below this is in the RAM map (where it is RAM).
static RAM_MAPPED: AtomicU64 = AtomicU64::new(0);

/// A program's address space.
struct Space {
    /// Physical address of its PML4.
    pml4: u64,
    /// Pages of the window it has touched.
    pages: usize,
}

static SPACES: SpinLock<[Option<Space>; MAX_TASKS]> = SpinLock::new([const { None }; MAX_TASKS]);
/// Program spaces that exist, for the self-tests.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// A pointer through which the kernel reaches physical address `phys` in every space: identity
/// below the window, the RAM map above it.
fn reach(phys: u64) -> u64 {
    if phys < PROGRAM_BASE {
        phys
    } else {
        RAM_MAP + phys
    }
}

/// The physical address behind a kernel pointer: an identity-mapped one, or one in the RAM map.
pub fn virt_to_phys(addr: u64) -> u64 {
    if (RAM_MAP..RAM_MAP + RAM_MAP_SIZE).contains(&addr) {
        addr - RAM_MAP
    } else {
        addr
    }
}

fn table(phys: u64) -> *mut Table {
    reach(phys & ADDR_MASK) as *mut Table
}

const PAGE_LAYOUT: Layout = match Layout::from_size_align(PAGE as usize, PAGE as usize) {
    Ok(layout) => layout,
    Err(_) => panic!(),
};

/// A zeroed page from the heap, as a physical address.
fn new_page() -> Option<u64> {
    let ptr = unsafe { alloc_zeroed(PAGE_LAYOUT) };
    (!ptr.is_null()).then(|| virt_to_phys(ptr as u64))
}

/// Gives a page back to the heap; `entry` is its address or a table entry pointing at it.
fn free_page(entry: u64) {
    unsafe { dealloc(reach(entry & ADDR_MASK) as *mut u8, PAGE_LAYOUT) };
}

fn usable(map: &[boot_info::MemoryRegion]) -> impl Iterator<Item = (u64, u64)> + '_ {
    map.iter().filter(|r| r.is_usable()).map(|r| (r.base, r.base.saturating_add(r.length)))
}

/// The end of the program window: the RAM that goes on without a gap from `PROGRAM_BASE`, in
/// whole 2 MiB pages below 4 GiB. With less than 16 MiB of it, 16 MiB if nothing else is there.
fn find_window_end(map: &[boot_info::MemoryRegion]) -> u64 {
    let mut end = PROGRAM_BASE;
    while let Some(next) = usable(map).filter(|&(s, e)| s <= end && e > end).map(|(_, e)| e).max() {
        end = next;
    }
    end = end.min(4 * GIB) / PAGE_2M * PAGE_2M;
    if end < PROGRAM_BASE + MIN_WINDOW {
        // Stop below the next thing the memory map names (ACPI tables, say).
        let next = map
            .iter()
            .filter(|r| r.base.saturating_add(r.length) > PROGRAM_BASE)
            .map(|r| r.base.max(PROGRAM_BASE))
            .filter(|&b| b >= end)
            .min()
            .unwrap_or(u64::MAX);
        end = end.max((PROGRAM_BASE + MIN_WINDOW).min(next / PAGE_2M * PAGE_2M));
    }
    end
}

/// Sets up the program window and the RAM map. Needs the BootInfo and the heap's low region.
pub fn init() {
    let cr3 = crate::cpu::read_cr3() & ADDR_MASK;
    KERNEL_CR3.store(cr3, Ordering::Relaxed);
    let Some(info) = boot_info::get() else { return };
    let map = info.memory_map();
    let end = find_window_end(map);
    WINDOW_END.store(end, Ordering::Relaxed);
    unsafe {
        let pml4 = table(cr3);
        let pdpt = table((*pml4)[0]);
        // The window is unmapped in the kernel's space: a stray pointer into it faults.
        let mut page = PROGRAM_BASE;
        while page < end {
            let pd = table((*pdpt)[(page / GIB) as usize]);
            (*pd)[((page % GIB) / PAGE_2M) as usize] = 0;
            page += PAGE_2M;
        }

        let ram_pdpt = &raw mut RAM_PDPT.0;
        let mut mapped_to = RAM_MAP_SIZE;
        'regions: for (start, stop) in usable(map) {
            let mut page = start / PAGE_2M * PAGE_2M;
            while page < stop.min(RAM_MAP_SIZE) {
                let gib = (page / GIB) as usize;
                if (*ram_pdpt)[gib] == 0 {
                    let pd = if gib < 4 {
                        Some((&raw const RAM_PDS[gib]) as u64)
                    } else {
                        new_page()
                    };
                    let Some(pd) = pd else {
                        mapped_to = mapped_to.min(gib as u64 * GIB);
                        break 'regions;
                    };
                    (*ram_pdpt)[gib] = pd | PRESENT | WRITABLE;
                }
                let pd = table((*ram_pdpt)[gib]);
                (*pd)[((page % GIB) / PAGE_2M) as usize] = page | PRESENT | WRITABLE | LARGE;
                page += PAGE_2M;
            }
        }
        (*pml4)[1] = (&raw const RAM_PDPT) as u64 | PRESENT | WRITABLE;
        RAM_MAPPED.store(mapped_to, Ordering::Relaxed);
        core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack));
    }
}

/// Physical memory below this is reachable through the RAM map.
pub fn ram_mapped() -> u64 {
    RAM_MAPPED.load(Ordering::Relaxed)
}

/// The kernel's page tables, which every task uses when it is not running a program.
pub fn kernel_cr3() -> u64 {
    KERNEL_CR3.load(Ordering::Relaxed)
}

/// The end of the program window; equal to `PROGRAM_BASE` if this machine has none.
pub fn window_end() -> u64 {
    WINDOW_END.load(Ordering::Relaxed)
}

/// The size of a program's memory, `PROGRAM_BASE` to `window_end()`.
pub fn window_size() -> u64 {
    window_end() - PROGRAM_BASE
}

pub fn in_window(addr: u64) -> bool {
    (PROGRAM_BASE..window_end()).contains(&addr)
}

/// The GiBs the window touches, as PDPT indexes.
fn window_gibs() -> core::ops::Range<usize> {
    let end = window_end();
    if end == PROGRAM_BASE {
        return 0..0;
    }
    (PROGRAM_BASE / GIB) as usize..((end - 1) / GIB) as usize + 1
}

/// Makes an empty program space for task `task` and returns its CR3, or `None` if the heap
/// cannot hold its tables. A space the task still had is freed first.
pub fn create(task: usize) -> Option<u64> {
    destroy(task);
    let pml4 = unsafe { (&raw const PML4S[task]) as u64 };
    let mut tables = [0u64; 6];
    let mut made = 0;
    let fail = |tables: &[u64]| {
        for &t in tables {
            free_page(t);
        }
        None
    };
    unsafe {
        let kernel = table(kernel_cr3());
        *table(pml4) = *kernel;
        let Some(pdpt) = new_page() else { return fail(&tables[..made]) };
        tables[made] = pdpt;
        made += 1;
        let kernel_pdpt = table((*kernel)[0]);
        *table(pdpt) = *kernel_pdpt;
        (*table(pml4))[0] = pdpt | ((*kernel)[0] & !ADDR_MASK);
        for gib in window_gibs() {
            let Some(pd) = new_page() else { return fail(&tables[..made]) };
            tables[made] = pd;
            made += 1;
            *table(pd) = *table((*kernel_pdpt)[gib]);
            (*table(pdpt))[gib] = pd | ((*kernel_pdpt)[gib] & !ADDR_MASK);
        }
    }
    SPACES.lock()[task] = Some(Space { pml4, pages: 0 });
    LIVE.fetch_add(1, Ordering::Relaxed);
    Some(pml4)
}

/// Frees a task's program space and every page it touched. The task must not be using it (the
/// running task loads the kernel's tables first).
pub fn destroy(task: usize) {
    let Some(space) = SPACES.lock().get_mut(task).and_then(Option::take) else { return };
    LIVE.fetch_sub(1, Ordering::Relaxed);
    let (first, end) = (PROGRAM_BASE, window_end());
    unsafe {
        let pdpt = (*table(space.pml4))[0];
        for gib in window_gibs() {
            let pd = (*table(pdpt))[gib];
            let mut page = first.max(gib as u64 * GIB);
            while page < end.min((gib as u64 + 1) * GIB) {
                let pde = (*table(pd))[((page % GIB) / PAGE_2M) as usize];
                if pde & PRESENT != 0 {
                    for &pte in (*table(pde)).iter() {
                        if pte & PRESENT != 0 {
                            free_page(pte);
                        }
                    }
                    free_page(pde);
                }
                page += PAGE_2M;
            }
            free_page(pd);
        }
        free_page(pdpt);
    }
}

/// What `handle_fault` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    /// Not a fault of a program's window: handle it as before.
    NotMine,
    /// A page was mapped; run the instruction again.
    Mapped,
    /// The heap has no page left for it.
    OutOfMemory,
}

/// Gives the window page at `addr` of the space `pml4` a zeroed page if it has none. Returns
/// whether it made one, or `None` if the heap had no page.
unsafe fn map(pml4: u64, addr: u64) -> Option<bool> {
    unsafe {
        let pdpt = (*table(pml4))[0];
        let pd = table((*table(pdpt))[(addr / GIB) as usize]);
        let pde = &mut (*pd)[((addr % GIB) / PAGE_2M) as usize];
        if *pde & PRESENT == 0 {
            *pde = new_page()? | PRESENT | WRITABLE;
        }
        let pte = &mut (*table(*pde))[((addr % PAGE_2M) / PAGE) as usize];
        if *pte & PRESENT != 0 {
            return Some(false);
        }
        *pte = new_page()? | PRESENT | WRITABLE;
        Some(true)
    }
}

/// A page fault at `addr` with `error_code`: gives the running program's window a page there if
/// it has none yet. Runs with interrupts off, in the faulting task, on its own stack.
pub fn handle_fault(addr: u64, error_code: u64) -> Fault {
    if error_code & PRESENT != 0 || !in_window(addr) {
        return Fault::NotMine;
    }
    let task = crate::task::current();
    let mut spaces = SPACES.lock();
    let Some(space) = spaces.get_mut(task).and_then(Option::as_mut) else { return Fault::NotMine };
    if crate::cpu::read_cr3() & ADDR_MASK != space.pml4 {
        return Fault::NotMine;
    }
    match unsafe { map(space.pml4, addr) } {
        Some(made) => {
            space.pages += made as usize;
            crate::cpu::invlpg(addr);
            Fault::Mapped
        }
        None => Fault::OutOfMemory,
    }
}

/// Maps `[start, end)` of a task's window at once, for its stack: an interrupt pushes its frame
/// on the program's stack, and a page fault there could lose the interrupt. False if the heap
/// ran out (what was mapped stays, and goes with the space).
pub fn populate(task: usize, start: u64, end: u64) -> bool {
    let end = end.min(window_end());
    let mut page = start.max(PROGRAM_BASE) / PAGE * PAGE;
    while page < end {
        // 2 MiB per hold of the lock, so interrupts are not off for long.
        let mut spaces = SPACES.lock();
        let Some(space) = spaces.get_mut(task).and_then(Option::as_mut) else { return false };
        let chunk_end = end.min((page / PAGE_2M + 1) * PAGE_2M);
        while page < chunk_end {
            match unsafe { map(space.pml4, page) } {
                Some(made) => space.pages += made as usize,
                None => return false,
            }
            page += PAGE;
        }
    }
    true
}

/// Bytes of window a task's program has touched, if it runs one.
pub fn memory_of(task: usize) -> Option<u64> {
    SPACES.lock().get(task)?.as_ref().map(|s| s.pages as u64 * PAGE)
}

/// How many program spaces exist.
pub fn live_spaces() -> usize {
    LIVE.load(Ordering::Relaxed)
}

/// Where the kernel reaches physical `[addr, addr + len)` from the shell (`peek`, `poke`): the
/// address itself, or for the program window (unmapped in the kernel's space) its RAM map alias.
/// `None` if part of it is in the window but not RAM.
pub fn shell_reach(addr: u64, len: u64) -> Option<u64> {
    let end = addr.checked_add(len)?;
    if end <= PROGRAM_BASE || addr >= window_end() {
        return Some(addr);
    }
    let ram = boot_info::get().is_some_and(|info| {
        usable(info.memory_map()).any(|(s, e)| s <= addr && e >= end) && end <= ram_mapped()
    });
    ram.then(|| RAM_MAP + addr)
}

/// Frees what a task that ended (or was killed) still had.
pub fn release_task(task: usize) {
    destroy(task);
}

const IA32_PAT: u32 = 0x277;
/// PAT entry 1 (selected by PWT alone) is made write-combining; it is write-through by default,
/// which nothing else uses.
const PAT_ENTRY1_WC: u64 = 0x01 << 8;
const PAT_ENTRY1_MASK: u64 = 0xFF << 8;
const PDE_PWT: u64 = 1 << 3;
const PDE_PCD: u64 = 1 << 4;
const PDE_PAT: u64 = 1 << 12;

/// Makes device registers at `[base, base + len)` (below 4 GiB) uncached, whatever the firmware's
/// memory types say: reads and writes of registers must reach the device, in order.
pub fn set_uncached(base: u64, len: u64) {
    if base.saturating_add(len) > 4 * GIB || len == 0 {
        return;
    }
    let pml4 = table(kernel_cr3());
    let mut page = base / PAGE_2M * PAGE_2M;
    while page < base + len {
        unsafe {
            let pdpt = table((*pml4)[0]);
            let pd = table((*pdpt)[(page / GIB) as usize]);
            let entry = &mut (*pd)[((page % GIB) / PAGE_2M) as usize];
            if *entry & LARGE != 0 {
                *entry = (*entry & !(PDE_PWT | PDE_PAT)) | PDE_PCD;
            }
        }
        crate::cpu::invlpg(page);
        page += PAGE_2M;
    }
}

/// Makes `[base, base + len)` write-combining, so drawing into a framebuffer is fast on real
/// hardware (the BIOS usually leaves video memory uncached, which is many times slower). Only for
/// addresses between 1 GiB and 4 GiB outside the program window: their tables are stage2's, which
/// program spaces share unless the window reaches that GiB. Does nothing on a CPU without PAT.
pub fn set_write_combining(base: u64, len: u64) {
    let has_pat = crate::cpu::cpuid(1, 0).edx & (1 << 16) != 0;
    if !has_pat || base < GIB || base.saturating_add(len) > 4 * GIB || len == 0 {
        return;
    }
    let pat = crate::cpu::read_msr(IA32_PAT);
    let wanted = (pat & !PAT_ENTRY1_MASK) | PAT_ENTRY1_WC;
    if pat != wanted {
        crate::cpu::write_msr(IA32_PAT, wanted);
    }
    let pml4 = table(kernel_cr3());
    let mut page = base / PAGE_2M * PAGE_2M;
    while page < base + len {
        unsafe {
            let pdpt = table((*pml4)[0]);
            let pd = table((*pdpt)[(page / GIB) as usize]);
            let entry = &mut (*pd)[((page % GIB) / PAGE_2M) as usize];
            if *entry & LARGE != 0 {
                *entry = (*entry & !(PDE_PCD | PDE_PAT)) | PDE_PWT;
            }
        }
        crate::cpu::invlpg(page);
        page += PAGE_2M;
    }
}
