//! Background jobs (`clock &`): programs and scripts that run in a task with no window, so you
//! can keep working while they do, and that keep running when their window closes or the
//! desktop ends.
//!
//! A job is a task of kind `task::Kind::Job` (`task::spawn_job`, started by `Shell::start_job`).
//! It has a screen like every task, which nothing shows until `fg` gives it a window on the
//! windowed desktop (`task::attach`); closing that window only detaches it again
//! (`wm::close_task`), and leaving the desktop closes no job. What a job prints also goes into a
//! ring of its last `OUTPUT` bytes (`console`), which `jobs -o` prints and `fg` follows outside the
//! windowed desktop. A job gets keys only through a focused window of its own: if it asks for one
//! meanwhile it waits, and `tasks` and `jobs` say "needs input" (`input::read_key_until`). Jobs
//! never pump input (only the task in front or the desktop's manager does).
//!
//! Only `kill` (or `kill -f`), the job ending or a restart stop it. How it ended is kept
//! (`task::Finished` with `job` set) until the terminal that started it prints a line like
//! `[task 5] clock finished (exit code 0)` before its next prompt (`report_finished`); the
//! output of the last `KEPT` jobs that ended stays for `jobs -o`.

use crate::console::Stdout;
use crate::shell::{self, Shell};
use crate::task::{self, Exit, Finished};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// How much of a job's output is kept: its last 16 KiB.
pub const OUTPUT: usize = 16 * 1024;
/// How many jobs that ended keep their output for `jobs -o`.
pub const KEPT: usize = 8;

/// The last bytes written, up to a fixed size: older bytes make way for new ones.
pub struct Ring {
    buf: Box<[u8]>,
    /// Where the oldest byte is.
    start: usize,
    len: usize,
    /// Every byte ever written, counted (where `bytes_since` starts from).
    total: u64,
}

impl Ring {
    /// An empty ring of `size` bytes, or `None` if the heap cannot hold it.
    pub fn try_new(size: usize) -> Option<Ring> {
        let buf = crate::heap::try_vec(size, 0u8)?.into_boxed_slice();
        Some(Ring { buf, start: 0, len: 0, total: 0 })
    }

    /// Adds bytes at the end, dropping the oldest ones if it is full.
    pub fn push(&mut self, bytes: &[u8]) {
        let size = self.buf.len();
        self.total = self.total.wrapping_add(bytes.len() as u64);
        if size == 0 {
            return;
        }
        let bytes = &bytes[bytes.len().saturating_sub(size)..];
        for &b in bytes {
            let end = (self.start + self.len) % size;
            self.buf[end] = b;
            if self.len < size {
                self.len += 1;
            } else {
                self.start = (self.start + 1) % size;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// How many bytes were ever written to it.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Appends to `out` the bytes written after the first `from` (all that are still kept when
    /// more were written since than it holds), as far as `out`'s spare capacity goes (it is not
    /// grown: this runs under the console's lock). Returns `total()`.
    pub fn bytes_since(&self, from: u64, out: &mut Vec<u8>) -> u64 {
        let size = self.buf.len();
        let new = self.total.saturating_sub(from).min(self.len as u64) as usize;
        let skip = self.len - new;
        let room = out.capacity() - out.len();
        for i in skip..self.len.min(skip + room) {
            out.push(self.buf[(self.start + i) % size]);
        }
        self.total
    }
}

/// The end of `text` holding its last `lines` lines (a last line without a line break counts).
pub fn last_lines(text: &[u8], lines: usize) -> &[u8] {
    let body = text.strip_suffix(b"\n").unwrap_or(text);
    let mut seen = 0;
    for (i, &b) in body.iter().enumerate().rev() {
        if b == b'\n' {
            seen += 1;
            if seen == lines {
                return &text[i + 1..];
            }
        }
    }
    if lines == 0 {
        &text[text.len()..]
    } else {
        text
    }
}

/// A job's run time as minutes and seconds, from timer ticks: `2:05`.
pub fn run_time(ticks: u64) -> String {
    let seconds = ticks / crate::pit::TICK_HZ;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// What the terminal that started a job prints when it has ended.
pub fn finish_line(f: &Finished) -> String {
    let (id, name) = (f.id, f.name());
    match f.exit {
        Exit::Done => format!("[task {id}] {name} finished (exit code 0)"),
        Exit::Code(code) => format!("[task {id}] {name} finished (exit code {code})"),
        Exit::Crashed(vector) => {
            format!("[task {id}] {name} crashed: {}", crate::interrupts::exception_name(vector as u64))
        }
        Exit::Stopped => format!("[task {id}] {name} was stopped"),
        Exit::Killed => format!("[task {id}] {name} was ended at once (kill -f)"),
        Exit::Failed => format!("[task {id}] {name} failed ('jobs -o {id}' shows why)"),
    }
}

/// The second line of a toast about a job that ended: `finished (exit code 0)`, `exited with
/// code 3`, `crashed: <exception>`.
pub fn toast_text(f: &Finished) -> String {
    match f.exit {
        Exit::Done => String::from("finished (exit code 0)"),
        Exit::Code(code) => format!("exited with code {code}"),
        Exit::Crashed(vector) => format!("crashed: {}", crate::interrupts::exception_name(vector as u64)),
        Exit::Stopped => String::from("was stopped"),
        Exit::Killed => String::from("was ended at once"),
        Exit::Failed => String::from("failed"),
    }
}

/// Whether a toast about this ending is an error one (the bar is red).
pub fn toast_is_error(f: &Finished) -> bool {
    !matches!(f.exit, Exit::Done | Exit::Stopped)
}

/// The STATE column of `jobs` for a job that has ended.
pub fn ended_state(exit: Exit) -> String {
    match exit {
        Exit::Done => String::from("done"),
        Exit::Code(code) => format!("exit code {code}"),
        Exit::Crashed(_) => String::from("crashed"),
        Exit::Stopped => String::from("stopped"),
        Exit::Killed => String::from("killed"),
        Exit::Failed => String::from("failed"),
    }
}

/// The jobs `jobs` and the Task Manager list: the ones that exist, and the ones that ended and
/// were not reported yet, each job once. A job that ends takes a moment to be reaped (it is
/// `Dead` in `task::list` until then, and `finished_jobs` reaps it), so the ended ones are asked
/// for last and drop out of the first list.
pub fn listing() -> (Vec<task::Info>, Vec<Finished>) {
    let mut running: Vec<task::Info> = task::list().into_iter().filter(|t| t.kind == task::Kind::Job).collect();
    let ended = task::finished_jobs();
    running.retain(|t| !ended.iter().any(|f| f.id == t.id));
    (running, ended)
}

/// Prints how the jobs that the running task started have ended, one line each, and forgets
/// them (the shells call this before every prompt).
pub fn report_finished() {
    let me = task::id_of(task::current());
    for f in task::take_finished_jobs(me) {
        crate::println!("{}", finish_line(&f));
    }
}

/// A job's task: runs the program or script `path` with `args` in folder `cwd`, as the shell
/// would, with its output on the job's own screen (and ring). An error is printed there too, and
/// makes the job `Failed` unless a program's own ending says more; one that only says it was
/// asked to stop (`kill`) is not printed, and the job was `Stopped`.
pub fn run(path: &str, args: &[String], cwd: &str) {
    let me = task::current();
    let mut shell = Shell::with_cwd(cwd);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(error) = shell.run_file(path, &args, &mut Stdout) {
        if task::close_requested(me) {
            task::set_exit(Exit::Stopped);
        } else {
            shell::report(error);
            task::set_exit_if_done(Exit::Failed);
        }
    }
}

/// Self-test of the pure parts: the ring, `last_lines` and the run time.
pub fn check() {
    let mut ring = Ring::try_new(8).expect("a small ring");
    let mut out = Vec::with_capacity(16);
    assert_eq!((ring.len(), ring.bytes_since(0, &mut out)), (0, 0));
    ring.push(b"abc");
    ring.push(b"de");
    assert_eq!(ring.bytes_since(0, &mut out), 5);
    assert_eq!(out, b"abcde");
    out.clear();
    assert_eq!(ring.bytes_since(3, &mut out), 5);
    assert_eq!(out, b"de", "only what came after");
    ring.push(b"fghij");
    out.clear();
    ring.bytes_since(0, &mut out);
    assert_eq!((out.as_slice(), ring.len(), ring.total()), (&b"cdefghij"[..], 8, 10), "the oldest make way");
    out.clear();
    ring.bytes_since(1, &mut out);
    assert_eq!(out, b"cdefghij", "lost bytes are skipped");
    ring.push(b"0123456789xyz");
    out.clear();
    assert_eq!(ring.bytes_since(10, &mut out), 23);
    assert_eq!(out, b"56789xyz", "a write longer than the ring keeps its end");
    out.clear();
    ring.bytes_since(16, &mut out);
    assert_eq!(out, b"6789xyz");
    let mut small = Vec::with_capacity(3);
    ring.bytes_since(0, &mut small);
    assert_eq!(small, b"567", "only as much as the buffer holds, never grown");

    assert_eq!(last_lines(b"a\nb\nc\n", 2), b"b\nc\n");
    assert_eq!(last_lines(b"a\nb\nc", 2), b"b\nc");
    assert_eq!(last_lines(b"a\nb\n", 5), b"a\nb\n");
    assert_eq!(last_lines(b"", 3), b"");
    assert_eq!(last_lines(b"a\nb\n", 0), b"");
    assert_eq!(run_time(0), "0:00");
    assert_eq!(run_time(12_550), "2:05");
}
