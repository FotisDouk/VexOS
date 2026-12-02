//! Running a boot check so that its failure does not stop the computer.
//!
//! A check fails by panicking (`assert!`, or a CPU fault the kernel cannot handle). In the test
//! build that ends the run. On a user's PC it must not end the boot: the shell is where the user
//! would fix whatever made the check fail. So `run` calls the check with a resume point saved
//! (like C's `setjmp`), and if the check panics, the panic handler calls `recover`, which jumps
//! back to it (`longjmp`) and `run` returns the panic's message.
//!
//! Nothing between the check and the panic is unwound: what those frames owned on the heap is
//! lost, and locks they held would stay held. So `recover` only resumes when that is safe (see
//! `refusal`): in the task that started the check, with no spinlock held, outside IRQ handlers
//! and the scheduler, with no program running in that task, and not after an NMI, double fault or
//! machine check. Otherwise the panic stops the machine as it always did.

use crate::{interrupts, program, task};
use alloc::string::String;
use core::arch::global_asm;
use core::fmt::{self, Write};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicUsize, Ordering};

/// What `selftest_guarded_call` saves and `selftest_resume` loads: rbx, rbp, r12-r15 (the
/// registers a caller keeps), the stack pointer after the call returns, and its return address.
#[repr(C)]
struct Resume([u64; 8]);

static mut RESUME: Resume = Resume([0; 8]);

const NOBODY: usize = usize::MAX;
/// The task whose check is guarded right now, or `NOBODY`.
static ARMED: AtomicUsize = AtomicUsize::new(NOBODY);
/// The name of that check, for the message when it cannot be carried on from.
static mut NAME: &str = "";

/// The failed check's message, written by `recover` (interrupts off, one CPU) and read by `run`
/// after the jump. Fixed size: the heap may be what failed.
const MESSAGE_MAX: usize = 300;
static mut MESSAGE: [u8; MESSAGE_MAX] = [0; MESSAGE_MAX];
static MESSAGE_LEN: AtomicUsize = AtomicUsize::new(0);

global_asm!(
    r#"
    .pushsection .text.selftest_guard, "ax"

    // u64 selftest_guarded_call(usize test, Resume *resume): 1 when the check returns,
    // 0 when selftest_resume comes back here instead.
    .global selftest_guarded_call
    selftest_guarded_call:
        mov [rsi], rbx
        mov [rsi + 8], rbp
        mov [rsi + 16], r12
        mov [rsi + 24], r13
        mov [rsi + 32], r14
        mov [rsi + 40], r15
        lea rax, [rsp + 8]
        mov [rsi + 48], rax
        mov rax, [rsp]
        mov [rsi + 56], rax
        sub rsp, 8
        call {call_check}
        add rsp, 8
        mov eax, 1
        ret

    // ! selftest_resume(const Resume *resume): returns 0 from the selftest_guarded_call that
    // filled `resume`, with that caller's registers and stack.
    .global selftest_resume
    selftest_resume:
        mov rbx, [rdi]
        mov rbp, [rdi + 8]
        mov r12, [rdi + 16]
        mov r13, [rdi + 24]
        mov r14, [rdi + 32]
        mov r15, [rdi + 40]
        mov rsp, [rdi + 48]
        xor eax, eax
        jmp qword ptr [rdi + 56]

    .popsection
    "#,
    call_check = sym call_check,
);

extern "C" {
    fn selftest_guarded_call(test: usize, resume: *mut Resume) -> u64;
    fn selftest_resume(resume: *const Resume) -> !;
}

/// `test` is a `fn()` passed through the assembly as a plain number.
extern "C" fn call_check(test: usize) {
    let test: fn() = unsafe { core::mem::transmute(test) };
    test();
}

/// Runs `test` in the running task. Returns its panic message if it panicked and the boot can
/// carry on; a panic it cannot carry on from stops the machine before this returns.
///
/// After an `Err` the check's leftovers are still there: tasks it started, a screen it showed, the
/// colour of a CPU exception dump. `selftest::clean_up` deals with them.
pub fn run(name: &'static str, test: fn()) -> Result<(), String> {
    let interrupts = crate::cpu::interrupts_enabled();
    MESSAGE_LEN.store(0, Ordering::Relaxed);
    unsafe { NAME = name };
    ARMED.store(task::current(), Ordering::Release);
    let returned = unsafe { selftest_guarded_call(test as usize, &raw mut RESUME) };
    ARMED.store(NOBODY, Ordering::Release);
    if returned != 0 {
        return Ok(());
    }
    // Back from `recover`, with interrupts off (the panic handler turned them off).
    if interrupts {
        crate::cpu::sti();
    }
    let len = MESSAGE_LEN.load(Ordering::Acquire).min(MESSAGE_MAX);
    let message: &[u8; MESSAGE_MAX] = unsafe { &*(&raw const MESSAGE) };
    let bytes = &message[..len];
    Err(String::from_utf8_lossy(bytes).into_owned())
}

/// Where a panic happened, for `refusal`.
#[derive(Clone, Copy)]
pub struct At {
    /// The running task, and the one whose check is guarded.
    pub task: usize,
    pub armed: usize,
    /// Spinlocks held when it happened.
    pub locks: usize,
    /// IRQ handlers and scheduler runs under way (`interrupts::handling`).
    pub handling: usize,
    /// The CPU exception that caused it, if one did.
    pub fault: Option<u64>,
    /// A program is running in the task.
    pub program: bool,
}

const VEC_NMI: u64 = 2;
const VEC_DOUBLE_FAULT: u64 = 8;
const VEC_MACHINE_CHECK: u64 = 18;

/// Why the boot cannot carry on after this panic, or `None` if it can.
pub fn refusal(at: At) -> Option<&'static str> {
    if at.task != at.armed {
        // Its own stack, and the scheduler thinks it is running.
        Some("it happened in a task the check started")
    } else if at.locks != 0 {
        Some("a lock was held")
    } else if at.handling != 0 {
        // An IRQ not acknowledged yet would never come again.
        Some("it happened in an interrupt handler")
    } else if matches!(at.fault, Some(VEC_NMI | VEC_DOUBLE_FAULT | VEC_MACHINE_CHECK)) {
        Some("a hardware fault or a broken stack")
    } else if at.program {
        Some("a program was running")
    } else {
        None
    }
}

/// Called by the panic handler first thing (interrupts off, the console unlocked), with the
/// spinlocks held when the panic began. If a guarded check panicked and the boot can carry on,
/// it jumps back into that check's `run` and does not return. Otherwise it returns (saying why,
/// if a check was guarded) and the panic stops the machine.
pub fn recover(info: &PanicInfo, locks_at_panic: usize) {
    let armed = ARMED.swap(NOBODY, Ordering::AcqRel);
    if armed == NOBODY {
        return;
    }
    let fault = interrupts::take_fatal();
    let at = At {
        task: task::current(),
        armed,
        locks: locks_at_panic.max(fault.map_or(0, |(_, locks)| locks)),
        handling: interrupts::handling(),
        fault: fault.map(|(vector, _)| vector),
        program: program::is_running(),
    };
    if let Some(why) = refusal(at) {
        let name = unsafe { NAME };
        crate::println!("selftest: {name} failed, and the system cannot go on: {why}");
        return;
    }
    let mut out = Message { len: 0, line_break: false, full: false };
    let _ = write!(out, "{}", info.message());
    if let Some(at) = info.location() {
        let _ = write!(out, " ({}:{})", at.file(), at.line());
    }
    MESSAGE_LEN.store(out.len, Ordering::Release);
    // A fault check that failed may have left the expected-fault hook armed.
    drop(interrupts::take_caught_fault());
    unsafe { selftest_resume(&raw const RESUME) }
}

/// Writes into `MESSAGE` on one line: a line break and the spaces after it become ", ". Ends in
/// "..." if it is cut.
struct Message {
    len: usize,
    /// A line break was the last thing written (it becomes ", " before the next text).
    line_break: bool,
    full: bool,
}

impl Write for Message {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            if c == '\n' {
                self.line_break = true;
                continue;
            }
            if self.line_break {
                if c == ' ' {
                    continue;
                }
                self.line_break = false;
                self.push(", ");
            }
            self.push(c.encode_utf8(&mut [0; 4]));
        }
        Ok(())
    }
}

impl Message {
    /// Appends `text`, or "..." and nothing more once it does not fit.
    fn push(&mut self, text: &str) {
        if self.full {
            return;
        }
        let buf = unsafe { &mut *(&raw mut MESSAGE) };
        if self.len + text.len() > MESSAGE_MAX - 3 {
            buf[self.len..self.len + 3].copy_from_slice(b"...");
            self.len += 3;
            self.full = true;
            return;
        }
        buf[self.len..self.len + text.len()].copy_from_slice(text.as_bytes());
        self.len += text.len();
    }
}
