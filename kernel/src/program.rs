//! Running programs: `.vex` executables, and `.asm` files assembled in memory first.
//!
//! A program is loaded at `PROGRAM_BASE` and runs in ring 0 with full privileges, on its own
//! stack at the top of the program region. It ends by returning (`ret`, exit code in rax) or
//! with system call 0. If it faults, or the user presses Ctrl-C, the interrupt handler sends
//! the CPU to `program_return`, which restores the kernel stack saved at entry.
//!
//! Any number of programs can run at once, one per task: each has its own memory from
//! `PROGRAM_BASE` to `paging::window_end()`, which gets RAM page by page as the program touches it
//! (see `paging.rs`). All state of a running program is kept per task, indexed by the task's slot.
//!
//! System calls: `int 0x80` with the number in rax, arguments in rdi, rsi, rdx, r10, r8, r9 (see
//! `syscall_args`); the result comes back in rax (negative = error). See `syscall` for the list.

use crate::input::{self, Key};
use crate::interrupts::{self, InterruptFrame};
use crate::shell::{CmdError, CmdResult};
use crate::task::{self, MAX_TASKS};
use crate::vga::Color;
use crate::{console, fs, gdt, paging};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use kfs::FileType;

pub const PROGRAM_BASE: u64 = vasm::PROGRAM_BASE;
/// The stack at the top of a program's memory, mapped before it starts.
pub const STACK_SIZE: u64 = 1024 * 1024;
const MAPPED_LIMIT: u64 = 1 << 32;

const RFLAGS_IF: u64 = 1 << 9;
const RFLAGS_DF: u64 = 1 << 10;

/// Per task slot: a program is running.
static RUNNING: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// Per task slot: kernel RSP saved by `program_enter`, restored by `program_return`.
static KERNEL_RSP: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Ending {
    Returned = 0,
    Exited = 1,
    Crashed = 2,
    Stopped = 3,
}

static ENDING: [AtomicU8; MAX_TASKS] = [const { AtomicU8::new(Ending::Returned as u8) }; MAX_TASKS];
static CRASH_VECTOR: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];

/// State for system calls while a program runs. Each task only touches its own entry, from its
/// own thread of execution (directly or from `int 0x80`).
struct Context {
    out: *mut (dyn Write + 'static),
    args: String,
    cwd: String,
}

static mut CONTEXTS: [Option<Context>; MAX_TASKS] = [const { None }; MAX_TASKS];

#[allow(static_mut_refs)]
fn context() -> Option<&'static mut Context> {
    unsafe { CONTEXTS[task::current()].as_mut() }
}

core::arch::global_asm!(
    r#"
    .global program_enter
    .global program_return
program_enter:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov [rdx], rsp
    mov rsp, rsi
    xor ebp, ebp
    call rdi
program_return:
    mov rdx, [rip + {current}]
    lea rcx, [rip + {kernel_rsp}]
    mov rsp, [rcx + rdx * 8]
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret
    "#,
    current = sym task::CURRENT,
    kernel_rsp = sym KERNEL_RSP,
);

extern "sysv64" {
    /// Calls `entry` on the stack `stack_top`, saving the kernel RSP in `*saved_rsp`; returns
    /// the program's rax.
    fn program_enter(entry: u64, stack_top: u64, saved_rsp: *mut u64) -> u64;
    static program_return: u8;
}

/// True while the running task runs a program.
pub fn is_running() -> bool {
    is_running_in(task::current())
}

pub fn is_running_in(slot: usize) -> bool {
    RUNNING.get(slot).is_some_and(|r| r.load(Ordering::Relaxed))
}

/// Consumes a pending Ctrl-C of the running task (only set while a program runs).
pub fn take_break() -> bool {
    task::take_break(task::current())
}

/// Clears what an ended (or killed) task left behind.
pub fn forget(slot: usize) {
    if slot < MAX_TASKS {
        RUNNING[slot].store(false, Ordering::Relaxed);
        unsafe { CONTEXTS[slot] = None };
    }
}

fn in_program(rip: u64) -> bool {
    paging::in_window(rip)
}

/// Makes the interrupted program end: the `iretq` lands in `program_return`.
fn end_program(frame: &mut InterruptFrame, ending: Ending, rax: u64) {
    ENDING[task::current()].store(ending as u8, Ordering::Relaxed);
    frame.rip = &raw const program_return as u64;
    frame.cs = gdt::KERNEL_CODE as u64;
    frame.rflags = (frame.rflags | RFLAGS_IF) & !RFLAGS_DF;
    frame.rax = rax;
}

pub fn abort_crashed(frame: &mut InterruptFrame) {
    CRASH_VECTOR[task::current()].store(frame.vector, Ordering::Relaxed);
    end_program(frame, Ending::Crashed, u64::MAX);
}

/// Called after every IRQ: stops the program on Ctrl-C, but only if the interrupt hit program
/// code (not the kernel in the middle of a system call, which may hold locks).
pub fn check_break(frame: &mut InterruptFrame) {
    let slot = task::current();
    if is_running_in(slot) && task::break_pending(slot) && in_program(frame.rip) {
        task::take_break(slot);
        end_program(frame, Ending::Stopped, u64::MAX);
    }
}

/// Checks that a program-supplied buffer is in mapped memory, and gives the part of it in the
/// program's window its pages now: kernel code that holds a lock must never fault for one.
fn buffer(ptr: u64, len: u64) -> Option<(*mut u8, usize)> {
    let end = ptr.checked_add(len)?;
    if end > MAPPED_LIMIT {
        return None;
    }
    if len > 0 && ptr < paging::window_end() && end > PROGRAM_BASE && !paging::populate(task::current(), ptr, end) {
        return None;
    }
    Some((ptr as *mut u8, len as usize))
}

pub(crate) fn bytes<'a>(ptr: u64, len: u64) -> Option<&'a [u8]> {
    buffer(ptr, len).map(|(p, l)| unsafe { core::slice::from_raw_parts(p, l) })
}

pub(crate) fn bytes_mut<'a>(ptr: u64, len: u64) -> Option<&'a mut [u8]> {
    buffer(ptr, len).map(|(p, l)| unsafe { core::slice::from_raw_parts_mut(p, l) })
}

/// Key codes returned by system call 2 for keys that are not characters.
pub(crate) fn key_code(key: Key) -> u64 {
    match key {
        Key::Char(c) => c as u64,
        Key::Ctrl(c) => (c - b'a' + 1) as u64,
        Key::Enter => 10,
        Key::Backspace => 8,
        Key::Escape => 27,
        Key::Up => 0x100,
        Key::Down => 0x101,
        Key::Left => 0x102,
        Key::Right => 0x103,
        Key::Home => 0x104,
        Key::End => 0x105,
        Key::PageUp => 0x106,
        Key::PageDown => 0x107,
        Key::Delete => 0x108,
        Key::Insert => 0x109,
        Key::Alt(c) => 0x200 + c as u64,
        Key::Combo { key, mods } => {
            use crate::input::Named;
            let base = match key {
                Named::Up => 0x100,
                Named::Down => 0x101,
                Named::Left => 0x102,
                Named::Right => 0x103,
                Named::Home => 0x104,
                Named::End => 0x105,
                Named::PageUp => 0x106,
                Named::PageDown => 0x107,
                Named::Delete => 0x108,
                Named::Insert => 0x109,
                Named::Escape => 27,
                Named::Tab => 9,
                Named::F(n) => 0x10F + n as u64,
                Named::Win => 0x120,
                Named::Menu => 0x121,
                Named::Char(c) => c as u64,
            };
            // Modifier bits: Shift 0x1000, Ctrl 0x2000, Alt 0x4000, Win 0x8000 (MOD_* 1, 2, 4, 8).
            base | ((mods as u64) << 12)
        }
        // Never returned: system call 2 ends the program instead.
        Key::Close => ERR,
        // Never delivered: programs do not ask for mouse events.
        Key::Mouse(_) => 0,
    }
}

const ERR: u64 = u64::MAX; // -1

/// The six argument registers of a system call, in order: rdi, rsi, rdx, r10, r8, r9 (r10
/// instead of rcx, as in the Linux ABI). No call uses the 5th and 6th yet.
pub(crate) fn syscall_args(frame: &InterruptFrame) -> [u64; 6] {
    [frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8, frame.r9]
}

/// Handles `int 0x80`. Runs with interrupts as the program had them (trap gate).
pub fn syscall(frame: &mut InterruptFrame) {
    let Some(ctx) = context() else {
        frame.rax = ERR;
        return;
    };
    if take_break() {
        end_program(frame, Ending::Stopped, ERR);
        return;
    }
    let out = unsafe { &mut *ctx.out };
    let all = syscall_args(frame);
    let [a, b, c, d, _, _] = all;
    let path = |ptr: u64, len: u64| -> Option<String> {
        let raw = bytes(ptr, len)?;
        Some(kfs::resolve(&ctx.cwd, core::str::from_utf8(raw).ok()?))
    };
    frame.rax = match frame.rax {
        // exit(code)
        0 => return end_program(frame, Ending::Exited, a),
        // print(ptr, len)
        1 => match bytes(a, b) {
            Some(text) => {
                for &ch in text {
                    let _ = out.write_char(if ch == b'\n' || (0x20..0x7F).contains(&ch) { ch as char } else { '?' });
                }
                b
            }
            None => ERR,
        },
        // read_key() -> character or key code
        2 => match input::read_key() {
            Key::Ctrl(b'c') | Key::Close => return end_program(frame, Ending::Stopped, ERR),
            key => key_code(key),
        },
        // read_line(buf, max) -> length
        3 => match bytes_mut(a, b) {
            Some(buf) => match read_line(out, buf) {
                Some(len) => len as u64,
                None => return end_program(frame, Ending::Stopped, ERR),
            },
            None => ERR,
        },
        // uptime_ms()
        4 => crate::pit::uptime_ms(),
        // sleep(ms); 0 lets other tasks run first
        5 => {
            if a == 0 {
                task::yield_now();
            } else {
                crate::pit::sleep_ms(a);
            }
            0
        }
        // file_read(path, path_len, buf, max) -> bytes read
        6 => match (path(a, b), bytes_mut(c, d)) {
            (Some(p), Some(buf)) => match fs::with(|fs| fs.read(&p)) {
                Ok(data) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    n as u64
                }
                Err(_) => ERR,
            },
            _ => ERR,
        },
        // file_write(path, path_len, buf, len) -> 0
        7 => match (path(a, b), bytes(c, d)) {
            (Some(p), Some(data)) => fs::with(|fs| fs.write(&p, data)).map_or(ERR, |_| 0),
            _ => ERR,
        },
        // args(buf, max) -> length of the argument string
        8 => match bytes_mut(a, b) {
            Some(buf) => {
                let n = ctx.args.len().min(buf.len());
                buf[..n].copy_from_slice(&ctx.args.as_bytes()[..n]);
                ctx.args.len() as u64
            }
            None => ERR,
        },
        // clear()
        9 => {
            console::clear();
            0
        }
        // set_color(fg, bg)
        10 if a < 16 && b < 16 => {
            console::set_color(Color::ALL[a as usize].1, Color::ALL[b as usize].1);
            0
        }
        // print_dec(value)
        11 => {
            let _ = write!(out, "{}", a as i64);
            0
        }
        // print_hex(value)
        12 => {
            let _ = write!(out, "{a:#x}");
            0
        }
        // time() -> seconds since 1970-01-01, in the time set with `date -s`
        13 => crate::clock::unix_now() as u64,
        // screen_size() -> columns | rows << 16, of the program's screen
        14 => (console::cols() as u64 & 0xFFFF) | (console::rows() as u64 & 0xFFFF) << 16,
        // windows, drawing and 3D (`vexwin.rs`)
        n if crate::vexwin::is_call(n) => match crate::vexwin::call(n, all) {
            Some(v) => v,
            None => return end_program(frame, Ending::Stopped, ERR),
        },
        _ => ERR,
    };
}

/// Line input for system call 3. Returns `None` on Ctrl-C.
fn read_line(out: &mut dyn Write, buf: &mut [u8]) -> Option<usize> {
    let mut len = 0;
    loop {
        match input::read_key() {
            Key::Enter => {
                let _ = out.write_char('\n');
                return Some(len);
            }
            Key::Ctrl(b'c') | Key::Close => return None,
            Key::Backspace if len > 0 => {
                len -= 1;
                let _ = out.write_str("\x08 \x08");
            }
            Key::Char(c) if c != b'\t' && len < buf.len() => {
                buf[len] = c;
                len += 1;
                let _ = out.write_char(c as char);
            }
            _ => {}
        }
    }
}

/// Why no program can run on this machine.
pub fn no_window_error() -> CmdError {
    CmdError::Message(alloc::format!(
        "programs cannot run here: the memory map leaves no room at {PROGRAM_BASE:#x}, where they run"
    ))
}

/// Loads `image` at PROGRAM_BASE in a new address space of the running task and runs it.
/// Program output goes to `out`.
pub fn run_image(image: &[u8], entry: u32, zero_fill: u32, args: &str, cwd: &str, out: &mut dyn Write) -> CmdResult {
    let me = task::current();
    if is_running() {
        return Err("a program is already running".into());
    }
    let size = paging::window_size();
    if size < STACK_SIZE * 2 {
        return Err(no_window_error());
    }
    if image.len() as u64 + zero_fill as u64 > size - STACK_SIZE {
        return Err(CmdError::Message(alloc::format!(
            "program too large ({} MiB at most on this machine)",
            (size - STACK_SIZE) >> 20
        )));
    }
    const NO_MEMORY: &str = "not enough memory to start the program";
    let Some(cr3) = paging::create(me) else { return Err(NO_MEMORY.into()) };
    let stack_top = paging::window_end();
    // The image and the stack get their pages now; the rest as the program touches it.
    let image_end = PROGRAM_BASE + image.len() as u64;
    if !paging::populate(me, stack_top - STACK_SIZE, stack_top) || !paging::populate(me, PROGRAM_BASE, image_end) {
        paging::destroy(me);
        return Err(NO_MEMORY.into());
    }
    task::set_cr3(cr3);
    unsafe {
        core::ptr::copy_nonoverlapping(image.as_ptr(), PROGRAM_BASE as *mut u8, image.len());
        // The context outlives the call below, and is cleared before `out` goes away.
        let raw: *mut (dyn Write + '_) = &mut *out;
        CONTEXTS[me] = Some(Context {
            out: core::mem::transmute::<*mut (dyn Write + '_), *mut (dyn Write + 'static)>(raw),
            args: String::from(args),
            cwd: String::from(cwd),
        });
    }
    ENDING[me].store(Ending::Returned as u8, Ordering::Relaxed);
    // A Ctrl-C from before is dropped, but not a close request (`kill`, a closed window): then the
    // program stops at once, as it would have had it been running.
    if !task::close_requested(me) {
        task::take_break(me);
    }
    RUNNING[me].store(true, Ordering::Relaxed);
    let rax = unsafe {
        program_enter(PROGRAM_BASE + entry as u64, stack_top, KERNEL_RSP[me].as_ptr())
    };
    RUNNING[me].store(false, Ordering::Relaxed);
    let context = unsafe { CONTEXTS[me].take() };
    drop(context);
    // Programs can do anything, including `cli`; the kernel needs interrupts.
    crate::cpu::sti();
    task::set_cr3(paging::kernel_cr3());
    paging::destroy(me);
    // A window of the program goes with it, and an error ending says so in a toast.
    crate::vexwin::forget(me);
    if crate::wm::progwin::program_ended(me) {
        let toast = match ENDING[me].load(Ordering::Relaxed) {
            x if x == Ending::Crashed as u8 => {
                Some(alloc::format!("crashed: {}", interrupts::exception_name(CRASH_VECTOR[me].load(Ordering::Relaxed))))
            }
            x if x == Ending::Returned as u8 || x == Ending::Exited as u8 => {
                (rax as i64 != 0).then(|| alloc::format!("exited with code {}", rax as i64))
            }
            _ => None,
        };
        if let Some(text) = toast {
            crate::wm::progwin::push_toast(crate::wm::progwin::last_title(me), text);
        }
    }

    match ENDING[me].load(Ordering::Relaxed) {
        x if x == Ending::Crashed as u8 => {
            let vector = CRASH_VECTOR[me].load(Ordering::Relaxed);
            task::set_exit(task::Exit::Crashed(vector as u8));
            Err(CmdError::Message(alloc::format!("program crashed: {}", interrupts::exception_name(vector))))
        }
        x if x == Ending::Stopped as u8 => {
            task::set_exit(task::Exit::Stopped);
            input::clear_queue(me);
            let _ = writeln!(out, "^C");
            Err("program stopped (Ctrl-C)".into())
        }
        _ => {
            let code = rax as i64;
            task::set_exit(if code == 0 { task::Exit::Done } else { task::Exit::Code(code) });
            if code != 0 {
                let _ = writeln!(out, "[exit code {code}]");
            }
            Ok(())
        }
    }
}

/// Assembles assembly source for running or saving, with errors that name the file and line.
pub fn assemble(path: &str, source: &[u8]) -> Result<vasm::Program, CmdError> {
    assemble_with_sizes(path, source).map(|(program, _)| program)
}

/// Like `assemble`, also returning how many bytes each source line produced (for `asm -l`).
pub fn assemble_with_sizes(path: &str, source: &[u8]) -> Result<(vasm::Program, Vec<usize>), CmdError> {
    let text = core::str::from_utf8(source).map_err(|_| CmdError::from("the file is not valid text"))?;
    vasm::assemble_with_sizes(text, PROGRAM_BASE)
        .map_err(|e| CmdError::Message(alloc::format!("{path}, line {}: {}", e.line, e.message)))
}

/// Runs a `.vex` or `.asm` file.
pub fn run_path(path: &str, args: &[&str], cwd: &str, out: &mut dyn Write) -> CmdResult {
    let data = fs::with(|fs| fs.read(path))?;
    let args: Vec<&str> = args.to_vec();
    let args = args.join(" ");
    match FileType::from_name(path) {
        FileType::Exe => {
            let (header, image) = vasm::parse_vex(&data).map_err(|e| CmdError::Message(alloc::format!("{path}: {e}")))?;
            run_image(image, header.entry, header.zero_fill, &args, cwd, out)
        }
        FileType::Asm => {
            let program = assemble(path, &data)?;
            run_image(&program.image, program.entry, program.zero_fill, &args, cwd, out)
        }
        _ => Err(CmdError::Message(alloc::format!("{path} is not a program"))),
    }
}
