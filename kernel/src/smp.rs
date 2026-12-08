//! The other CPUs (cores): started at boot as helpers that share out heavy drawing work.
//!
//! VexOS runs its tasks on the first CPU (the bootstrap processor). The others, found in the
//! ACPI MADT, are started with INIT and start-up IPIs through the local APIC (`apstart.asm`
//! takes them into long mode with the kernel's page tables), get a stack, interrupt stacks and
//! a TSS of their own, and then wait (`hlt`) for work. Interrupts from devices still go to the
//! first CPU through the 8259 PIC, so BIOS calls keep working.
//!
//! Work is a job of `n` parts (`run`): the caller wakes the helpers with an IPI (vector
//! `VEC_WAKE`), every CPU takes parts until none are left, and `run` returns when all are done.
//! The 3D renderer shares its vertices and its bands of rows this way (`gfx::g3d::set_parallel`).
//! A helper runs a part in the caller's address space (its CR3). If a part faults or panics on a
//! helper (a program's page not there yet, a bug), the helper gives it up and goes back to
//! waiting, and the caller runs that part itself afterwards, where faults are handled as usual.

use crate::{acpi, cpu, gdt, interrupts, paging, pit};
use alloc::vec::Vec;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The start-up page and its parameters (Bootloader/config.inc, apstart.asm).
const APSTART_ADDR: usize = 0x5000;
const APSTART_PARAMS: usize = APSTART_ADDR + 0xF00;
const P_CR3: usize = 0;
const P_CR4: usize = 8;
const P_CR0: usize = 16;
const P_EFER: usize = 24;
const P_STACK: usize = 32;
const P_ENTRY: usize = 40;
const P_INDEX: usize = 48;
static APSTART: &[u8] = include_bytes!("../../build/apstart.bin");

/// The interrupt that wakes the helpers, and the local APIC's spurious vector on them.
const VEC_WAKE: u8 = 0xF0;
const VEC_SPURIOUS: u8 = 0xFF;

const MSR_APIC_BASE: u32 = 0x1B;
const MSR_PAT: u32 = 0x277;
const MSR_EFER: u32 = 0xC000_0080;
const APIC_BASE_X2: u64 = 1 << 10;
const APIC_BASE_ENABLE: u64 = 1 << 11;

// Local APIC registers: MMIO offsets (xAPIC); the x2APIC MSR is 0x800 + offset / 16.
const REG_ID: usize = 0x20;
const REG_TPR: usize = 0x80;
const REG_EOI: usize = 0xB0;
const REG_SVR: usize = 0xF0;
const REG_ICR_LOW: usize = 0x300;
const REG_ICR_HIGH: usize = 0x310;
const REG_LVT_TIMER: usize = 0x320;
const REG_LVT_LINT0: usize = 0x350;
const REG_LVT_LINT1: usize = 0x360;
const REG_LVT_ERROR: usize = 0x370;
const LVT_MASKED: u32 = 1 << 16;
const SVR_ENABLE: u32 = 1 << 8;
const ICR_PENDING: u32 = 1 << 12;
const ICR_INIT: u32 = 0x0000_4500;
const ICR_STARTUP: u32 = 0x0000_4600;
const ICR_ALL_BUT_SELF: u32 = 0x000C_0000;

/// A helper's memory: its stack, then one stack for each of the four interrupt stacks.
const STACK_SIZE: usize = 64 * 1024;
const IST_SIZE: usize = 16 * 1024;
const BLOCK_SIZE: usize = STACK_SIZE + 4 * IST_SIZE;

/// The local APIC: its MMIO address (identity mapped), or 0 in x2APIC mode (MSRs). The wake
/// interrupt's stub reads it to acknowledge.
static APIC: AtomicU64 = AtomicU64::new(0);
static X2APIC: AtomicBool = AtomicBool::new(false);
/// The address of the EOI register, or 0 in x2APIC mode (for the wake stub).
static EOI_ADDR: AtomicU64 = AtomicU64::new(0);

/// How many helpers are running, and the CPUs the MADT lists (this one included).
static HELPERS: AtomicUsize = AtomicUsize::new(0);
static LISTED: AtomicUsize = AtomicUsize::new(1);
/// The helpers' memory, one block each, in one piece (so a stack pointer tells a helper).
static BLOCKS_START: AtomicU64 = AtomicU64::new(0);
static BLOCKS_END: AtomicU64 = AtomicU64::new(0);
/// Set by a helper once it is running (its index + 1).
static STARTED: AtomicUsize = AtomicUsize::new(0);

/// A job: the parts, which to take next, how many are done, which failed on a helper.
struct Job {
    work: *const (dyn Fn(usize) + Sync + 'static),
    parts: usize,
    next: AtomicUsize,
    done: AtomicUsize,
    failed: AtomicU64,
    cr3: u64,
}

/// The job being shared out, if any; bumped `WAKES` tells the helpers to look.
static JOB: AtomicPtr<Job> = AtomicPtr::new(core::ptr::null_mut());
static WAKES: AtomicU64 = AtomicU64::new(0);
/// Helpers that may be looking at `JOB` (the caller waits for none before its job goes).
static USERS: AtomicUsize = AtomicUsize::new(0);
/// A job is being shared out (another `run` meanwhile runs its parts on its own).
static BUSY: AtomicBool = AtomicBool::new(false);
/// Each helper's job and part while it runs one (`NO_PART`: none).
const NO_PART: usize = usize::MAX;
static PART: [AtomicUsize; gdt::MAX_HELPERS] = [const { AtomicUsize::new(NO_PART) }; gdt::MAX_HELPERS];
static PART_JOB: [AtomicPtr<Job>; gdt::MAX_HELPERS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; gdt::MAX_HELPERS];
/// Each helper counts in `USERS` (it is in `help`).
static HELPING: [AtomicBool; gdt::MAX_HELPERS] = [const { AtomicBool::new(false) }; gdt::MAX_HELPERS];
/// Parts given up on a helper (faults and panics), and the last one: (vector or 0 for a panic,
/// address).
static GIVEN_UP: AtomicU32 = AtomicU32::new(0);
static LAST_GIVEN_UP: AtomicU64 = AtomicU64::new(0);

// The wake interrupt only acknowledges (the helper then looks for work); the spurious one does
// nothing.
global_asm!(
    r#"
    .global smp_wake_stub
smp_wake_stub:
    push rax
    push rcx
    push rdx
    mov rax, [rip + {eoi}]
    test rax, rax
    jz 2f
    mov dword ptr [rax], 0
    jmp 3f
2:
    mov ecx, 0x80B
    xor eax, eax
    xor edx, edx
    wrmsr
3:
    pop rdx
    pop rcx
    pop rax
    iretq

    .global smp_spurious_stub
smp_spurious_stub:
    iretq
    "#,
    eoi = sym EOI_ADDR,
);

extern "C" {
    fn smp_wake_stub();
    fn smp_spurious_stub();
}

fn apic_read(reg: usize) -> u32 {
    if X2APIC.load(Ordering::Relaxed) {
        cpu::read_msr(0x800 + (reg / 16) as u32) as u32
    } else {
        unsafe { core::ptr::read_volatile((APIC.load(Ordering::Relaxed) as usize + reg) as *const u32) }
    }
}

fn apic_write(reg: usize, value: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        cpu::write_msr(0x800 + (reg / 16) as u32, value as u64);
    } else {
        unsafe { core::ptr::write_volatile((APIC.load(Ordering::Relaxed) as usize + reg) as *mut u32, value) }
    }
}

/// This CPU's local APIC id.
fn apic_id() -> u32 {
    let id = apic_read(REG_ID);
    if X2APIC.load(Ordering::Relaxed) {
        id
    } else {
        id >> 24
    }
}

/// Sends an IPI (`icr`: delivery mode, vector, shorthand) to the CPU with APIC id `to`.
fn send_ipi(to: u32, icr: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        cpu::write_msr(0x830, (to as u64) << 32 | icr as u64);
        return;
    }
    apic_write(REG_ICR_HIGH, to << 24);
    apic_write(REG_ICR_LOW, icr);
    for _ in 0..100_000 {
        if apic_read(REG_ICR_LOW) & ICR_PENDING == 0 {
            break;
        }
        core::hint::spin_loop();
    }
}

/// Starts the other CPUs. Returns the line for the boot screen.
pub fn init() -> alloc::string::String {
    use alloc::format;
    if cpu::cpuid(1, 0).edx & (1 << 9) == 0 {
        return format!("1 (no local APIC)");
    }
    let base = cpu::read_msr(MSR_APIC_BASE);
    if base & APIC_BASE_ENABLE == 0 {
        return format!("1 (the local APIC is off)");
    }
    let x2 = base & APIC_BASE_X2 != 0;
    X2APIC.store(x2, Ordering::Relaxed);
    if !x2 {
        let mmio = base & 0xF_FFFF_F000;
        if mmio >= 1 << 32 {
            return format!("1 (the local APIC is above 4 GiB)");
        }
        paging::set_uncached(mmio, 0x1000);
        APIC.store(mmio, Ordering::Relaxed);
        EOI_ADDR.store(mmio + REG_EOI as u64, Ordering::Relaxed);
    }
    let me = apic_id();
    let Some(cpus) = acpi::local_apics() else { return format!("1 (no ACPI MADT)") };
    LISTED.store(cpus.len().max(1), Ordering::Relaxed);
    let others: Vec<u32> = cpus.into_iter().filter(|&id| id != me).take(gdt::MAX_HELPERS).collect();
    if others.is_empty() {
        return format!("1");
    }
    if crate::display::shift_at_boot() {
        return format!("{} found, 1 used (Shift held)", others.len() + 1);
    }
    // All helpers' memory in one piece.
    let Some(blocks) = crate::heap::try_vec(others.len() * BLOCK_SIZE, 0u8) else {
        return format!("{} found, 1 used (no memory for the others' stacks)", others.len() + 1);
    };
    let blocks = alloc::boxed::Box::leak(blocks.into_boxed_slice());
    BLOCKS_START.store(blocks.as_ptr() as u64, Ordering::Relaxed);
    BLOCKS_END.store(blocks.as_ptr() as u64 + blocks.len() as u64, Ordering::Relaxed);
    interrupts::set_gate(VEC_WAKE, smp_wake_stub as *const () as u64);
    interrupts::set_gate(VEC_SPURIOUS, smp_spurious_stub as *const () as u64);

    // The start-up page and the parameters every helper shares.
    unsafe {
        core::ptr::copy_nonoverlapping(APSTART.as_ptr(), APSTART_ADDR as *mut u8, APSTART.len().min(0xF00));
        let (cr0, cr4): (u64, u64);
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        param(P_CR3, paging::kernel_cr3());
        // (without PCIDE, which protected mode cannot set; the kernel does not use it)
        param(P_CR4, cr4 & !(1 << 17));
        param(P_CR0, cr0);
        // (LMA is the CPU's to set)
        param(P_EFER, cpu::read_msr(MSR_EFER) & !(1 << 10));
        param(P_ENTRY, helper_entry as *const () as u64);
    }
    HELPER_PAT.store(cpu::read_msr(MSR_PAT), Ordering::Relaxed);
    let mut running = 0;
    for &id in &others {
        let index = running;
        let block = BLOCKS_START.load(Ordering::Relaxed) + (index * BLOCK_SIZE) as u64;
        unsafe {
            param(P_STACK, block + STACK_SIZE as u64);
            param(P_INDEX, index as u64);
        }
        STARTED.store(0, Ordering::SeqCst);
        // INIT, then the start-up IPI twice if need be (the classic sequence).
        send_ipi(id, ICR_INIT);
        pit::delay_us(10_000);
        let vector = (APSTART_ADDR >> 12) as u32;
        let mut up = false;
        for _ in 0..2 {
            send_ipi(id, ICR_STARTUP | vector);
            for _ in 0..200 {
                if STARTED.load(Ordering::SeqCst) == index + 1 {
                    up = true;
                    break;
                }
                pit::delay_us(500);
            }
            if up {
                break;
            }
        }
        if up {
            running += 1;
            HELPERS.store(running, Ordering::SeqCst);
        } else {
            // Back to waiting for a start-up IPI, so it cannot start late on the next one's stack.
            send_ipi(id, ICR_INIT);
        }
    }
    if running > 0 {
        gfx::g3d::set_parallel(running + 1, run_parts);
    }
    if running == others.len() {
        format!("{} (the others help draw 3D)", running + 1)
    } else {
        format!("{} of {} started (the others help draw 3D)", running + 1, others.len() + 1)
    }
}

unsafe fn param(offset: usize, value: u64) {
    unsafe { core::ptr::write_volatile((APSTART_PARAMS + offset) as *mut u64, value) };
}

/// The PAT the helpers load (the kernel's, so memory types agree).
static HELPER_PAT: AtomicU64 = AtomicU64::new(0);

/// How many CPUs work on jobs (1 + the helpers), and how many the MADT lists.
pub fn cpus() -> (usize, usize) {
    (HELPERS.load(Ordering::Relaxed) + 1, LISTED.load(Ordering::Relaxed))
}

/// Parts given up on a helper so far, and the last one's (vector, address); vector 0 is a panic.
#[allow(dead_code)]
pub fn given_up() -> (u32, u64, u64) {
    let last = LAST_GIVEN_UP.load(Ordering::Relaxed);
    (GIVEN_UP.load(Ordering::Relaxed), last >> 56, last & 0x00FF_FFFF_FFFF_FFFF)
}

/// Where a helper starts (from apstart.asm), on its own stack.
extern "C" fn helper_entry(index: u64) -> ! {
    let index = index as usize;
    let block = BLOCKS_START.load(Ordering::Relaxed) + (index * BLOCK_SIZE) as u64;
    let mut ist = [0u64; 7];
    for (k, slot) in [gdt::IST_DOUBLE_FAULT, gdt::IST_NMI, gdt::IST_MACHINE_CHECK, gdt::IST_PAGE_FAULT].iter().enumerate() {
        ist[*slot as usize - 1] = block + (STACK_SIZE + (k + 1) * IST_SIZE) as u64;
    }
    gdt::load_on_helper(index, ist);
    interrupts::load_idt();
    cpu::write_msr(MSR_PAT, HELPER_PAT.load(Ordering::Relaxed));
    // The local APIC on, for the wake interrupt only: no timer, no LINT pins (the PIC's
    // interrupts go to the first CPU), every priority taken.
    apic_write(REG_SVR, SVR_ENABLE | VEC_SPURIOUS as u32);
    apic_write(REG_LVT_TIMER, LVT_MASKED);
    apic_write(REG_LVT_LINT0, LVT_MASKED);
    apic_write(REG_LVT_LINT1, LVT_MASKED);
    apic_write(REG_LVT_ERROR, LVT_MASKED);
    apic_write(REG_TPR, 0);
    STARTED.store(index + 1, Ordering::SeqCst);
    wait_for_work(index)
}

/// A helper's life: sleep until woken, help with the job if there is one, again.
fn wait_for_work(index: usize) -> ! {
    let mut seen = WAKES.load(Ordering::SeqCst);
    loop {
        cpu::cli();
        let wakes = WAKES.load(Ordering::SeqCst);
        if wakes != seen {
            seen = wakes;
            cpu::sti();
            help(index);
            continue;
        }
        // `sti; hlt`: a wake interrupt that came after the check ends the `hlt`.
        cpu::enable_and_hlt();
    }
}

/// Takes parts of the job, if there is one, until none are left.
fn help(index: usize) {
    USERS.fetch_add(1, Ordering::SeqCst);
    HELPING[index].store(true, Ordering::SeqCst);
    let job = JOB.load(Ordering::SeqCst);
    if !job.is_null() {
        let job = unsafe { &*job };
        if job.cr3 != cpu::read_cr3() {
            write_cr3(job.cr3);
        }
        PART_JOB[index].store(job as *const Job as *mut Job, Ordering::SeqCst);
        loop {
            let part = job.next.fetch_add(1, Ordering::SeqCst);
            if part >= job.parts {
                break;
            }
            PART[index].store(part, Ordering::SeqCst);
            unsafe { (*job.work)(part) };
            PART[index].store(NO_PART, Ordering::SeqCst);
            job.done.fetch_add(1, Ordering::SeqCst);
        }
        PART_JOB[index].store(core::ptr::null_mut(), Ordering::SeqCst);
        back_to_kernel_tables();
    }
    HELPING[index].store(false, Ordering::SeqCst);
    USERS.fetch_sub(1, Ordering::SeqCst);
}

fn write_cr3(value: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) value, options(nostack, preserves_flags)) };
}

fn back_to_kernel_tables() {
    let kernel = paging::kernel_cr3();
    if cpu::read_cr3() != kernel {
        write_cr3(kernel);
    }
}

/// Runs `work(i)` for every `i` in `0..parts` and returns when all have run: on the helpers too
/// when there are any (each part once, on one CPU), otherwise one after the other here.
pub fn run(parts: usize, work: &(dyn Fn(usize) + Sync)) {
    let alone = HELPERS.load(Ordering::Relaxed) == 0 || parts < 2 || parts > 64;
    if alone || BUSY.swap(true, Ordering::Acquire) {
        (0..parts).for_each(work);
        return;
    }
    // (The job lives on this stack: it is taken back below only once no helper can see it.)
    let work: *const (dyn Fn(usize) + Sync + '_) = work;
    let job = Job {
        work: unsafe { core::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const (dyn Fn(usize) + Sync + 'static)>(work) },
        parts,
        next: AtomicUsize::new(0),
        done: AtomicUsize::new(0),
        failed: AtomicU64::new(0),
        cr3: cpu::read_cr3(),
    };
    JOB.store(&job as *const Job as *mut Job, Ordering::SeqCst);
    WAKES.fetch_add(1, Ordering::SeqCst);
    send_ipi(0, ICR_ALL_BUT_SELF | VEC_WAKE as u32);
    loop {
        let part = job.next.fetch_add(1, Ordering::SeqCst);
        if part >= parts {
            break;
        }
        unsafe { (*job.work)(part) };
        job.done.fetch_add(1, Ordering::SeqCst);
    }
    while job.done.load(Ordering::SeqCst) < parts {
        core::hint::spin_loop();
    }
    JOB.store(core::ptr::null_mut(), Ordering::SeqCst);
    while USERS.load(Ordering::SeqCst) != 0 {
        core::hint::spin_loop();
    }
    let failed = job.failed.load(Ordering::SeqCst);
    BUSY.store(false, Ordering::Release);
    // What a helper gave up runs here, where its faults are handled (or reported) as usual.
    for part in (0..parts).filter(|&p| failed & (1 << p) != 0) {
        unsafe { (*job.work)(part) };
    }
}

/// `run` for `gfx::g3d::set_parallel`.
fn run_parts(parts: usize, work: &(dyn Fn(usize) + Sync)) {
    run(parts, work);
}

/// The helper whose memory holds `addr` (a stack pointer), if any.
fn helper_of(addr: u64) -> Option<usize> {
    let (start, end) = (BLOCKS_START.load(Ordering::Relaxed), BLOCKS_END.load(Ordering::Relaxed));
    (start != 0 && (start..end).contains(&addr)).then(|| ((addr - start) / BLOCK_SIZE as u64) as usize)
}

/// True on a helper CPU (its stack is in the helpers' memory).
pub fn on_helper() -> bool {
    let rsp: u64;
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    helper_of(rsp).is_some()
}

/// Gives up the part helper `index` is running: marks it failed (the caller of `run` runs it
/// again itself) and done.
fn give_up(index: usize, vector: u64, addr: u64) {
    GIVEN_UP.fetch_add(1, Ordering::Relaxed);
    LAST_GIVEN_UP.store((vector & 0xFF) << 56 | (addr & 0x00FF_FFFF_FFFF_FFFF), Ordering::Relaxed);
    let part = PART[index].swap(NO_PART, Ordering::SeqCst);
    let job = PART_JOB[index].swap(core::ptr::null_mut(), Ordering::SeqCst);
    if part != NO_PART && !job.is_null() {
        let job = unsafe { &*job };
        job.failed.fetch_or(1 << part, Ordering::SeqCst);
        job.done.fetch_add(1, Ordering::SeqCst);
    }
}

/// An exception on a helper (`interrupts::interrupt_dispatch` calls this first). Returns false
/// on the first CPU. On a helper: gives up the part and makes the CPU go back to waiting, on a
/// fresh stack, when the handler returns.
pub fn helper_fault(frame: &mut interrupts::InterruptFrame) -> bool {
    let Some(index) = helper_of(frame as *mut _ as u64) else { return false };
    let addr = if frame.vector == 14 { cpu::read_cr2() } else { frame.rip };
    give_up(index, frame.vector, addr);
    let block = BLOCKS_START.load(Ordering::Relaxed) + (index * BLOCK_SIZE) as u64;
    frame.rip = helper_recover as *const () as u64;
    // (A call's alignment: the stack 8 below a 16-byte boundary at the entry.)
    frame.rsp = block + STACK_SIZE as u64 - 8;
    frame.rflags = 0x2;
    frame.rdi = index as u64;
    frame.cs = gdt::KERNEL_CODE as u64;
    frame.ss = gdt::KERNEL_DATA as u64;
    true
}

/// A panic on a helper (the panic handler calls this first): gives up the part and goes back to
/// waiting. Returns on the first CPU.
pub fn helper_panic() {
    let rsp: u64;
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    let Some(index) = helper_of(rsp) else { return };
    give_up(index, 0, 0);
    let block = BLOCKS_START.load(Ordering::Relaxed) + (index * BLOCK_SIZE) as u64;
    unsafe {
        asm!(
            "mov rsp, {top}",
            "jmp {recover}",
            top = in(reg) block + STACK_SIZE as u64 - 8,
            recover = sym helper_recover,
            in("rdi") index as u64,
            options(noreturn),
        )
    }
}

/// Where a helper goes after giving up a part: no longer a user of the job, back to waiting.
extern "C" fn helper_recover(index: u64) -> ! {
    back_to_kernel_tables();
    if HELPING[index as usize].swap(false, Ordering::SeqCst) {
        USERS.fetch_sub(1, Ordering::SeqCst);
    }
    wait_for_work(index as usize)
}
