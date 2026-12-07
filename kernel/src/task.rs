//! Tasks and the scheduler: several things running at once on the one CPU.
//!
//! A task is a thread of kernel code with its own stack: a terminal (a shell), an editor, or a
//! program and the code that runs it. Every task runs in ring 0, like everything else. A task
//! that runs a program also has its own page tables, so each program sees its own memory at
//! `PROGRAM_BASE` (see `paging.rs`).
//!
//! Switching: every interrupt saves all registers on the current stack (`isr_common`), so the
//! saved stack pointer is a complete record of a task that is not running. `schedule` picks the
//! next task and returns its stack pointer (and page tables), and `isr_common` resumes it.
//! The scheduler runs after every IRQ (the 100 Hz timer gives each task a 10 ms time slice, round
//! robin) and on `int 0x81`, which tasks use to give up the CPU (`yield_now`, sleeping, waiting
//! for input, exiting).
//!
//! Priorities: a task is `Normal` or `Ui` (the desktop manager, which pumps all input). A ready UI
//! task runs before normal ones, and a keyboard or mouse IRQ that wakes it switches to it at
//! once, so a busy program cannot make the desktop lag. It cannot starve the others: at the end
//! of a full time slice a UI task goes behind the normal tasks, and it sleeps whenever it has
//! nothing to do. Normal tasks share the CPU round robin.
//!
//! Accounting: every timer tick is counted for the task it interrupted (`Info::ticks`). When a
//! task is freed, how it ended (`Exit`) is kept in a small table until someone collects it
//! (`take_finished`, `take_exit`); the oldest records go first if nobody does.
//!
//! Kinds: a task is a `Window` task (the shell, a terminal, an app: on the desktop it has a
//! window) or a background `Job` (`spawn_job`, see `job.rs`): no window unless `fg` attached one,
//! its output also kept in a ring, and nothing but `kill` or its own end stops it.
//!
//! Why this is safe without more locking: `SpinLock` disables interrupts while it is held, so a
//! task can only be interrupted (and switched away from) while it holds no lock. For the same
//! reason the scheduler may take the task table's lock: whoever it interrupted cannot hold it.
//! A task must never yield while it holds a lock (`yield_now` checks).
//!
//! Slot 0 is the boot task (the boot shell, later the desktop), which runs on the boot stack.
//! Slot 1 is the idle task, which halts the CPU when nothing else is ready.

use crate::interrupts::InterruptFrame;
use crate::sync::SpinLock;
use crate::{console, cpu, gdt, pit};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub const MAX_TASKS: usize = 64;
/// Kernel stack of each task (the boot task keeps the 64 KiB boot stack).
pub const STACK_SIZE: usize = 64 * 1024;
/// The boot task's slot.
pub const BOOT: usize = 0;
const IDLE: usize = 1;

const RFLAGS_IF: u64 = 1 << 9;
/// Bit 1 of RFLAGS is always set.
const RFLAGS_RESERVED: u64 = 1 << 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Free,
    Ready,
    /// Waiting until the tick count reaches `until`, or for input / Ctrl-C / a close request.
    Sleeping { until: u64, wake_on_input: bool },
    /// Ended; its stack and screen are freed by `reap`.
    Dead,
}

/// Scheduling class (see the module docs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    Normal,
    /// The desktop manager: runs first, and an input IRQ switches to it at once.
    Ui,
}

/// How a task ended: about the last program it ran, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Exit {
    /// It ended on its own and its last program (if any) returned 0.
    Done,
    /// Its last program ended with this non-zero exit code.
    Code(i64),
    /// Its last program crashed with this CPU exception.
    Crashed(u8),
    /// Its last program was stopped (Ctrl-C, or the task was asked to close).
    Stopped,
    /// It was ended at once by `kill`.
    Killed,
    /// A background job's command failed without a program's ending to tell (the program could
    /// not be started, or a script stopped at an error); its output says why.
    Failed,
}

/// What a task is to the desktop (see the module docs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The shell, a terminal, an editor, an app: on the desktop it has a window.
    Window,
    /// A background job (`clock &`): no window unless `fg` attached one.
    Job,
}

/// A task that has ended and been freed, until someone collects it. Holds no heap memory, so
/// an ended task gives all of its memory back at once.
#[derive(Clone, Copy, Debug)]
pub struct Finished {
    pub id: u32,
    /// The id of the task that started it.
    pub parent: u32,
    name: [u8; FINISHED_NAME],
    name_len: u8,
    pub exit: Exit,
    /// Timer ticks it ran for.
    pub ticks: u64,
    /// It was a background job.
    pub job: bool,
}

/// Bytes of a task's name kept in its `Finished` record.
const FINISHED_NAME: usize = 40;

impl Finished {
    /// The task's name, cut to `FINISHED_NAME` bytes.
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct StackChunk([u8; 16]);

struct Task {
    /// Shown to users; never reused. The boot task is 0.
    id: u32,
    name: String,
    state: State,
    /// Saved stack pointer (pointing at an `InterruptFrame`) while not running.
    rsp: u64,
    /// Page tables the task runs with.
    cr3: u64,
    stack: Option<Box<[StackChunk]>>,
    priority: Priority,
    /// Timer ticks that interrupted this task.
    ticks: u64,
    /// Id of the task that spawned it.
    parent: u32,
    exit: Exit,
    kind: Kind,
}

impl Task {
    const EMPTY: Task = Task {
        id: 0,
        name: String::new(),
        state: State::Free,
        rsp: 0,
        cr3: 0,
        stack: None,
        priority: Priority::Normal,
        ticks: 0,
        parent: 0,
        exit: Exit::Done,
        kind: Kind::Window,
    };
}

struct Tasks {
    slots: [Task; MAX_TASKS],
    next_id: u32,
    /// The normal task whose turn it is when no UI task runs (it may not be ready).
    turn: usize,
}

static TASKS: SpinLock<Tasks> =
    SpinLock::new(Tasks { slots: [const { Task::EMPTY }; MAX_TASKS], next_id: 1, turn: BOOT });

/// How many ended tasks are remembered until collected.
const FINISHED_LEN: usize = MAX_TASKS;

/// Ended tasks, oldest first. Only touched in normal context (`reap` and the collectors).
static FINISHED: SpinLock<Vec<Finished>> = SpinLock::new(Vec::new());
/// How many ended jobs wait for the desktop to toast them.
const TOASTS: usize = 8;
/// Jobs that ended and that the desktop has not shown a toast for, oldest first (a copy of the
/// `Finished` record: the shell's report takes the record itself).
static TOAST_QUEUE: SpinLock<[Option<Finished>; TOASTS]> = SpinLock::new([None; TOASTS]);

/// The running task's slot. `program.rs` reads it from assembly.
pub static CURRENT: AtomicUsize = AtomicUsize::new(BOOT);
/// The task whose screen is shown and which gets the keyboard.
static FOREGROUND: AtomicUsize = AtomicUsize::new(BOOT);
/// The scheduler is set up.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Ctrl-C for a task's program (set from the keyboard IRQ).
static BREAK: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// The task has been asked to close.
static CLOSE: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// A job that `fg` gave a window (on the windowed desktop): it has one until it is detached.
static ATTACHED: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// A job is waiting for a key (set and cleared by `input::read_key_until`).
static NEEDS_INPUT: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];

/// The software interrupt that enters the scheduler.
pub const VEC_YIELD: u64 = 0x81;

/// Why the scheduler runs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The timer: the time slice is over.
    Tick,
    /// Another IRQ (the keyboard or the mouse): only switch if the CPU was idle, or to a UI task
    /// it woke.
    Input,
    /// The task gave up the CPU.
    Yield,
}

/// Where `isr_common` continues: a stack pointer, and page tables to load first (0 = keep).
#[repr(C)]
pub struct Switch {
    pub rsp: u64,
    pub cr3: u64,
}

/// Sets up the boot task and the idle task. Needs the heap; call before enabling interrupts.
pub fn init() {
    let cr3 = cpu::read_cr3();
    {
        let mut tasks = TASKS.lock();
        let boot = &mut tasks.slots[BOOT];
        boot.id = 0;
        boot.name = String::from("shell");
        boot.state = State::Ready;
        boot.cr3 = cr3;
    }
    let (stack, rsp) = new_stack(idle_entry as *const () as u64, 0).expect("no memory for the idle task");
    let mut tasks = TASKS.lock();
    let idle = &mut tasks.slots[IDLE];
    idle.name = String::from("idle");
    idle.state = State::Ready;
    idle.cr3 = cr3;
    idle.stack = Some(stack);
    idle.rsp = rsp;
    drop(tasks);
    FINISHED.lock().reserve_exact(FINISHED_LEN);
    RUNNING.store(true, Ordering::Release);
}

extern "C" fn idle_entry(_: u64) -> ! {
    loop {
        cpu::enable_and_hlt();
    }
}

/// Allocates a stack with an `InterruptFrame` on top that starts `entry(arg)` with interrupts
/// enabled. Returns the stack and the stack pointer to resume, or `None` if the heap is full.
fn new_stack(entry: u64, arg: u64) -> Option<(Box<[StackChunk]>, u64)> {
    let mut stack = crate::heap::try_vec(STACK_SIZE / 16, StackChunk([0; 16]))?.into_boxed_slice();
    let top = stack.as_mut_ptr() as u64 + STACK_SIZE as u64;
    // The entry function sees a call frame: rsp + 8 is 16-aligned, with a 0 return address.
    let entry_rsp = top - 16 - 8;
    let frame_addr = (entry_rsp - 64 - size_of::<InterruptFrame>() as u64) & !15;
    let frame = InterruptFrame {
        r15: 0,
        r14: 0,
        r13: 0,
        r12: 0,
        r11: 0,
        r10: 0,
        r9: 0,
        r8: 0,
        rbp: 0,
        rdi: arg,
        rsi: 0,
        rdx: 0,
        rcx: 0,
        rbx: 0,
        rax: 0,
        vector: 0,
        error_code: 0,
        rip: entry,
        cs: gdt::KERNEL_CODE as u64,
        rflags: RFLAGS_IF | RFLAGS_RESERVED,
        rsp: entry_rsp,
        ss: gdt::KERNEL_DATA as u64,
    };
    unsafe {
        (entry_rsp as *mut u64).write(0);
        (frame_addr as *mut InterruptFrame).write(frame);
    }
    Some((stack, frame_addr))
}

type Entry = Box<dyn FnOnce() + Send>;

extern "C" fn task_entry(arg: u64) -> ! {
    let entry = unsafe { Box::from_raw(arg as *mut Entry) };
    entry();
    exit()
}

/// What `spawn` says when every task slot is taken.
pub const NO_SLOT: &str = "no free task slot";

/// Starts a new task running `f`, with its own screen. Returns its slot.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<usize, &'static str> {
    spawn_as(name, Kind::Window, None, f).map(|(slot, _)| slot)
}

/// Starts a background job running `f` (see `job.rs`): a task with its own screen and an output
/// ring, and no window. `program` is a program slot taken for it with `paging::reserve`, handed
/// over before it runs (on an error it stays the caller's to free). Returns its slot and its id
/// (a short job may have ended, and its slot gone to another task, before the caller asks).
pub fn spawn_job(name: &str, program: Option<usize>, f: impl FnOnce() + Send + 'static) -> Result<(usize, u32), &'static str> {
    spawn_as(name, Kind::Job, program, f)
}

fn spawn_as(
    name: &str,
    kind: Kind,
    program: Option<usize>,
    f: impl FnOnce() + Send + 'static,
) -> Result<(usize, u32), &'static str> {
    const NO_MEMORY: &str = "not enough memory for a new task";
    reap();
    // A job's output ring, made first: nothing can fail once the task has its id.
    let ring = match kind {
        Kind::Job => Some(Box::new(crate::job::Ring::try_new(crate::job::OUTPUT).ok_or(NO_MEMORY)?)),
        Kind::Window => None,
    };
    let entry: Box<Entry> = Box::new(Box::new(f));
    let arg = Box::into_raw(entry) as u64;
    let drop_entry = || drop(unsafe { Box::from_raw(arg as *mut Entry) });
    let Some((stack, rsp)) = new_stack(task_entry as *const () as u64, arg) else {
        drop_entry();
        return Err(NO_MEMORY);
    };
    let name = String::from(name);
    let cr3 = crate::paging::kernel_cr3();
    let parent = id_of(current());

    let mut tasks = TASKS.lock();
    let Some(slot) = (0..MAX_TASKS).find(|&i| i != BOOT && i != IDLE && tasks.slots[i].state == State::Free) else {
        drop(tasks);
        drop_entry();
        return Err(NO_SLOT);
    };
    // Reserved, and not runnable until it has a screen. `reap` skips it: it has no stack yet.
    tasks.slots[slot].state = State::Dead;
    tasks.slots[slot].kind = kind;
    drop(tasks);
    BREAK[slot].store(false, Ordering::Relaxed);
    CLOSE[slot].store(false, Ordering::Relaxed);
    ATTACHED[slot].store(false, Ordering::Relaxed);
    NEEDS_INPUT[slot].store(false, Ordering::Relaxed);
    crate::input::clear_queue(slot);
    crate::mouse::forget(slot);
    crate::wm::forget(slot);
    if !console::create_screen(slot) {
        TASKS.lock().slots[slot].state = State::Free;
        drop(stack);
        drop_entry();
        return Err(NO_MEMORY);
    }

    let id = {
        let mut tasks = TASKS.lock();
        let id = tasks.next_id;
        tasks.next_id += 1;
        id
    };
    // Before it can run: its first words go into the ring, and its program finds its slot.
    if let Some(ring) = ring {
        console::install_output(slot, id, ring);
    }
    if let Some(program) = program {
        crate::paging::give(program, slot);
    }
    let mut tasks = TASKS.lock();
    let task = &mut tasks.slots[slot];
    task.id = id;
    task.name = name;
    task.rsp = rsp;
    task.cr3 = cr3;
    task.stack = Some(stack);
    task.priority = Priority::Normal;
    task.ticks = 0;
    task.parent = parent;
    task.exit = Exit::Done;
    task.kind = kind;
    task.state = State::Ready;
    Ok((slot, id))
}

/// Frees the stacks and screens of tasks that have ended, and records how they ended.
pub fn reap() {
    let current = current();
    loop {
        let found = {
            let mut tasks = TASKS.lock();
            (0..MAX_TASKS)
                .find(|&i| i != current && tasks.slots[i].state == State::Dead && tasks.slots[i].stack.is_some())
                .map(|i| {
                    let task = &mut tasks.slots[i];
                    let stack = task.stack.take();
                    let name = core::mem::take(&mut task.name);
                    let mut len = name.len().min(FINISHED_NAME);
                    while !name.is_char_boundary(len) {
                        len -= 1;
                    }
                    let job = task.kind == Kind::Job;
                    // A job that ended on its own after `kill` asked it to was stopped.
                    let stopped = job && task.exit == Exit::Done && CLOSE[i].load(Ordering::Relaxed);
                    let mut finished = Finished {
                        id: task.id,
                        parent: task.parent,
                        name: [0; FINISHED_NAME],
                        name_len: len as u8,
                        exit: if stopped { Exit::Stopped } else { task.exit },
                        ticks: task.ticks,
                        job,
                    };
                    finished.name[..len].copy_from_slice(&name.as_bytes()[..len]);
                    (i, stack, name, finished)
                })
        };
        let Some((slot, stack, name, finished)) = found else { break };
        // Free outside the lock.
        drop(stack);
        drop(name);
        record_finished(finished);
        ATTACHED[slot].store(false, Ordering::Relaxed);
        NEEDS_INPUT[slot].store(false, Ordering::Relaxed);
        // A job's output stays for `jobs -o` a while.
        console::retire_output(slot);
        console::remove_screen(slot);
        crate::paging::release_task(slot);
        crate::input::clear_queue(slot);
        crate::program::forget(slot);
        crate::vexwin::forget(slot);
        crate::wm::progwin::forget(slot);
        TASKS.lock().slots[slot].state = State::Free;
    }
}

/// Ends the running task.
pub fn exit() -> ! {
    cpu::cli();
    TASKS.lock().slots[current()].state = State::Dead;
    switch_away();
    unreachable!("a dead task was resumed");
}

/// Gives the CPU to the scheduler with interrupts off (`int 0x81`). Returns when this task runs
/// again, with the interrupt flag as it was.
fn switch_away() {
    if crate::sync::locks_held() != 0 {
        panic!("a task tried to give up the CPU while holding a lock");
    }
    unsafe { core::arch::asm!("int 0x81") };
}

/// Lets other ready tasks run first.
pub fn yield_now() {
    if RUNNING.load(Ordering::Acquire) {
        switch_away();
    }
}

fn sleep_state(state: State) {
    let restore = cpu::interrupts_enabled();
    cpu::cli();
    TASKS.lock().slots[current()].state = state;
    switch_away();
    if restore {
        cpu::sti();
    }
}

/// Sleeps until the tick count reaches `until`, or until Ctrl-C or a close request.
pub fn sleep_until(until: u64) {
    if !RUNNING.load(Ordering::Acquire) {
        while pit::ticks() < until {
            cpu::hlt();
        }
        return;
    }
    if pit::ticks() < until {
        sleep_state(State::Sleeping { until, wake_on_input: false });
    }
}

/// Waits a little for input: until the next tick, or a key on the PS/2 keyboard.
pub fn wait_input() {
    if !RUNNING.load(Ordering::Acquire) {
        cpu::cli();
        if crate::keyboard::has_scancode() || crate::mouse::has_packet() {
            cpu::sti();
        } else {
            cpu::enable_and_hlt();
        }
        return;
    }
    sleep_state(State::Sleeping { until: pit::ticks() + 1, wake_on_input: true });
}

/// Called from `interrupt_dispatch` with interrupts off, at the end of an IRQ or on `int 0x81`.
/// `frame` is where the interrupted task's registers were saved.
pub fn schedule(frame: *mut InterruptFrame, reason: Reason) -> Switch {
    let stay = Switch { rsp: frame as u64, cr3: 0 };
    if !RUNNING.load(Ordering::Acquire) {
        return stay;
    }
    let current = current();
    let mut tasks = TASKS.lock();
    tasks.slots[current].rsp = frame as u64;

    // Wake sleepers.
    let now = pit::ticks();
    let input = crate::keyboard::has_scancode() || crate::mouse::has_packet();
    for (i, task) in tasks.slots.iter_mut().enumerate() {
        if let State::Sleeping { until, wake_on_input } = task.state {
            let flagged = BREAK[i].load(Ordering::Relaxed) || CLOSE[i].load(Ordering::Relaxed);
            if now >= until || (wake_on_input && input) || flagged {
                task.state = State::Ready;
            }
        }
    }
    if reason == Reason::Tick {
        tasks.slots[current].ticks += 1;
    }

    let next = pick(&mut tasks, current, reason);
    if next == current {
        return stay;
    }
    CURRENT.store(next, Ordering::Relaxed);
    let task = &tasks.slots[next];
    let cr3 = if task.cr3 != cpu::read_cr3() { task.cr3 } else { 0 };
    Switch { rsp: task.rsp, cr3 }
}

/// The task to run next (see the module docs), after task `current` was interrupted for
/// `reason`. Moves `turn` along.
fn pick(tasks: &mut Tasks, current: usize, reason: Reason) -> usize {
    let ready = |tasks: &Tasks, i: usize| i != IDLE && tasks.slots[i].state == State::Ready;
    let is_ui = |tasks: &Tasks, i: usize| tasks.slots[i].priority == Priority::Ui;
    let current_ready = ready(tasks, current);
    let current_ui = is_ui(tasks, current);
    let current_normal = current != IDLE && !current_ui;
    // A ready UI task other than the current one.
    let ui = (1..MAX_TASKS).map(|step| (current + step) % MAX_TASKS).find(|&i| ready(tasks, i) && is_ui(tasks, i));

    if reason == Reason::Input && current_ready {
        return match ui {
            Some(i) if current_normal => {
                // Preempted: it gets the rest of its turn after the UI task.
                tasks.turn = current;
                i
            }
            _ => current,
        };
    }
    if current_normal {
        // Its time slice is over, or it gave up the CPU: the next normal task's turn.
        tasks.turn = (current + 1) % MAX_TASKS;
    }
    // A UI task that just used a whole time slice lets the normal tasks run first.
    let ui_first = !(reason == Reason::Tick && current_ui && current_ready);
    if let Some(i) = ui.filter(|_| ui_first) {
        return i;
    }
    let turn = tasks.turn;
    let normal = (0..MAX_TASKS).map(|step| (turn + step) % MAX_TASKS).find(|&i| ready(tasks, i) && !is_ui(tasks, i));
    if let Some(i) = normal {
        tasks.turn = i;
        return i;
    }
    match ui {
        Some(i) => i,
        None if current_ready => current,
        None => IDLE,
    }
}

pub fn current() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

pub fn foreground() -> usize {
    FOREGROUND.load(Ordering::Relaxed)
}

pub fn set_foreground(slot: usize) {
    FOREGROUND.store(slot, Ordering::Relaxed);
}

/// Numbers new tasks from 1 again, if no task but the boot and idle tasks exists (used after
/// the self-tests, whose tasks would otherwise use up the first ids).
pub fn restart_ids() {
    let mut tasks = TASKS.lock();
    let only_boot = (0..MAX_TASKS).all(|i| i == BOOT || i == IDLE || tasks.slots[i].state == State::Free);
    if only_boot {
        tasks.next_id = 1;
        drop(tasks);
        FINISHED.lock().clear();
        console::forget_outputs();
    }
}

/// Loads new page tables for the running task (and records them for when it resumes).
pub fn set_cr3(cr3: u64) {
    let restore = cpu::interrupts_enabled();
    cpu::cli();
    TASKS.lock().slots[current()].cr3 = cr3;
    unsafe { core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack)) };
    if restore {
        cpu::sti();
    }
}

// --- Priorities and how tasks end ---

pub fn set_priority(slot: usize, priority: Priority) {
    if let Some(task) = TASKS.lock().slots.get_mut(slot) {
        task.priority = priority;
    }
}

/// Records how the running task's last program ended (`program::run_image`).
pub fn set_exit(exit: Exit) {
    TASKS.lock().slots[current()].exit = exit;
}

/// `set_exit`, unless the running task's ending is already more than `Done`.
pub fn set_exit_if_done(exit: Exit) {
    let mut tasks = TASKS.lock();
    let task = &mut tasks.slots[current()];
    if task.exit == Exit::Done {
        task.exit = exit;
    }
}

fn record_finished(finished: Finished) {
    if finished.job {
        let mut queue = TOAST_QUEUE.lock();
        match queue.iter().position(Option::is_none) {
            Some(free) => queue[free] = Some(finished),
            None => {
                queue.rotate_left(1);
                queue[TOASTS - 1] = Some(finished);
            }
        }
    }
    let mut table = FINISHED.lock();
    if table.len() >= FINISHED_LEN {
        // The oldest window task's record goes first (nobody collects those on the desktop): a
        // job's stays for its terminal's next prompt and `jobs` while there are others.
        let oldest = table.iter().position(|f| !f.job).unwrap_or(0);
        table.remove(oldest);
    }
    // Never allocates: `init` reserved room for every record.
    table.push(finished);
}

/// Collects the ended tasks that task `parent` (an id) started, oldest first.
pub fn take_finished(parent: u32) -> Vec<Finished> {
    reap();
    let mut table = FINISHED.lock();
    let mut taken = Vec::new();
    table.retain(|f| {
        if f.parent == parent {
            taken.push(*f);
            false
        } else {
            true
        }
    });
    drop(table);
    taken
}

/// Takes the background jobs that ended since the last call (at most the last 8), oldest first:
/// what the windowed desktop shows toasts for. Without a desktop nobody asks, so the oldest are
/// dropped; the desktop empties it when it starts.
pub fn take_job_toasts() -> Vec<Finished> {
    reap();
    let mut queue = TOAST_QUEUE.lock();
    let taken: Vec<Finished> = queue.iter().flatten().copied().collect();
    *queue = [None; TOASTS];
    taken
}

/// Collects how the task with this id ended, if it has ended and nobody collected it yet.
pub fn take_exit(id: u32) -> Option<Exit> {
    reap();
    let mut table = FINISHED.lock();
    let at = table.iter().position(|f| f.id == id)?;
    Some(table.remove(at).exit)
}

/// Collects the ended background jobs that task `parent` (an id) started, oldest first (what
/// its shell reports before the next prompt). Other records stay.
pub fn take_finished_jobs(parent: u32) -> Vec<Finished> {
    reap();
    let mut table = FINISHED.lock();
    let mut taken = Vec::new();
    table.retain(|f| {
        if f.job && f.parent == parent {
            taken.push(*f);
            false
        } else {
            true
        }
    });
    drop(table);
    taken
}

/// The ended background jobs nobody has collected yet, oldest first (`jobs` lists them).
pub fn finished_jobs() -> Vec<Finished> {
    reap();
    let table = FINISHED.lock();
    let jobs: Vec<Finished> = table.iter().filter(|f| f.job).copied().collect();
    drop(table);
    jobs
}

/// Forgets every ended background job (`jobs -c`). Returns how many there were.
pub fn forget_finished_jobs() -> usize {
    reap();
    let mut table = FINISHED.lock();
    let before = table.len();
    table.retain(|f| !f.job);
    before - table.len()
}

// --- Background jobs ---

/// Task `slot` is a background job.
pub fn is_job(slot: usize) -> bool {
    TASKS.lock().slots.get(slot).is_some_and(|t| t.kind == Kind::Job && t.state != State::Free)
}

/// Gives job `slot` a window (`fg` on the windowed desktop): the desktop opens one for it.
pub fn attach(slot: usize) {
    if let Some(flag) = ATTACHED.get(slot) {
        flag.store(true, Ordering::Release);
    }
}

/// Takes job `slot`'s window away (it was closed, or the desktop ended); the job runs on.
pub fn detach(slot: usize) {
    if let Some(flag) = ATTACHED.get(slot) {
        flag.store(false, Ordering::Release);
    }
}

pub fn is_attached(slot: usize) -> bool {
    ATTACHED.get(slot).is_some_and(|f| f.load(Ordering::Acquire))
}

/// Job `slot` is waiting for a key (or not any more).
pub fn set_needs_input(slot: usize, on: bool) {
    if let Some(flag) = NEEDS_INPUT.get(slot) {
        flag.store(on, Ordering::Release);
    }
}

pub fn needs_input(slot: usize) -> bool {
    NEEDS_INPUT.get(slot).is_some_and(|f| f.load(Ordering::Acquire))
}

/// How many background jobs are running.
pub fn running_jobs() -> usize {
    TASKS.lock().slots.iter().filter(|t| t.kind == Kind::Job && !matches!(t.state, State::Free | State::Dead)).count()
}

// --- Ctrl-C and close requests ---

/// Ctrl-C for task `slot`'s program. Called from the keyboard IRQ: atomics only.
pub fn request_break(slot: usize) {
    if let Some(flag) = BREAK.get(slot) {
        flag.store(true, Ordering::Relaxed);
    }
}

pub fn break_pending(slot: usize) -> bool {
    BREAK.get(slot).is_some_and(|f| f.load(Ordering::Relaxed))
}

/// Consumes a pending Ctrl-C of task `slot`.
pub fn take_break(slot: usize) -> bool {
    BREAK.get(slot).is_some_and(|f| f.swap(false, Ordering::Relaxed))
}

/// Asks a task to end: its program stops, and whatever waits for input gets `Key::Close`.
pub fn close(slot: usize) {
    if slot < MAX_TASKS {
        CLOSE[slot].store(true, Ordering::Relaxed);
        BREAK[slot].store(true, Ordering::Relaxed);
    }
}

pub fn close_requested(slot: usize) -> bool {
    CLOSE.get(slot).is_some_and(|f| f.load(Ordering::Relaxed))
}

/// Ends a task at once, wherever it is. What it had allocated on the heap is lost. The boot
/// task, the idle task and the running task cannot be killed.
pub fn kill(slot: usize) -> bool {
    if slot == BOOT || slot == IDLE || slot == current() || slot >= MAX_TASKS {
        return false;
    }
    let mut tasks = TASKS.lock();
    let task = &mut tasks.slots[slot];
    if matches!(task.state, State::Free | State::Dead) {
        return false;
    }
    task.state = State::Dead;
    task.exit = Exit::Killed;
    true
}

// --- Looking at tasks ---

#[derive(Clone)]
pub struct Info {
    pub slot: usize,
    pub id: u32,
    pub name: String,
    pub state: State,
    pub priority: Priority,
    /// Timer ticks it has run for (10 ms each).
    pub ticks: u64,
    /// The id of the task that started it.
    pub parent: u32,
    pub kind: Kind,
    /// A job that `fg` gave a window.
    pub attached: bool,
    /// A job waiting for a key.
    pub needs_input: bool,
}

impl Info {
    /// On the desktop it has a window: it is not a job, or `fg` gave the job one.
    pub fn wants_window(&self) -> bool {
        self.kind == Kind::Window || self.attached
    }
}

/// The tasks that exist, except the idle task, in slot order.
pub fn list() -> Vec<Info> {
    let tasks = TASKS.lock();
    tasks
        .slots
        .iter()
        .enumerate()
        .filter(|&(i, t)| i != IDLE && !matches!(t.state, State::Free))
        .map(|(slot, t)| Info {
            slot,
            id: t.id,
            name: t.name.clone(),
            state: t.state,
            priority: t.priority,
            ticks: t.ticks,
            parent: t.parent,
            kind: t.kind,
            attached: is_attached(slot),
            needs_input: needs_input(slot),
        })
        .collect()
}

pub fn is_alive(slot: usize) -> bool {
    slot < MAX_TASKS && !matches!(TASKS.lock().slots[slot].state, State::Free | State::Dead)
}

/// The slot of the task with this id, if it is still running.
pub fn slot_of(id: u32) -> Option<usize> {
    let tasks = TASKS.lock();
    (0..MAX_TASKS).find(|&i| {
        i != IDLE && tasks.slots[i].id == id && !matches!(tasks.slots[i].state, State::Free | State::Dead)
    })
}

/// Timer ticks that interrupted the idle task: the time the CPU had nothing to do.
pub fn idle_ticks() -> u64 {
    TASKS.lock().slots[IDLE].ticks
}

pub fn id_of(slot: usize) -> u32 {
    TASKS.lock().slots.get(slot).map_or(0, |t| t.id)
}

pub fn name_of(slot: usize) -> String {
    TASKS.lock().slots.get(slot).map(|t| t.name.clone()).unwrap_or_default()
}

pub fn rename(slot: usize, name: &str) {
    let name = String::from(name);
    let old = TASKS.lock().slots.get_mut(slot).map(|t| core::mem::replace(&mut t.name, name));
    drop(old);
}

/// Waits until task `slot` has ended.
pub fn join(slot: usize) {
    while is_alive(slot) {
        sleep_until(pit::ticks() + 1);
    }
}

/// Boot self-test of `pick` on a made-up task table: round robin, UI first, input preemption,
/// and that neither class starves the other. Pure; panics on failure.
pub fn check_scheduler() {
    let mut table = Box::new(Tasks { slots: [const { Task::EMPTY }; MAX_TASKS], next_id: 1, turn: BOOT });
    let t = &mut *table;
    for i in [BOOT, 2, 3, 4] {
        t.slots[i].state = State::Ready;
    }
    t.slots[IDLE].state = State::Ready;
    // Normal tasks take turns on every tick.
    assert_eq!(pick(t, 2, Reason::Tick), 3);
    assert_eq!(pick(t, 3, Reason::Tick), 4);
    assert_eq!(pick(t, 4, Reason::Tick), BOOT, "wraps around");
    assert_eq!(pick(t, BOOT, Reason::Input), BOOT, "input with no UI task: stay");

    // A UI task that wakes runs first; afterwards the turn goes on where it was.
    t.slots[BOOT].priority = Priority::Ui;
    assert_eq!(pick(t, 2, Reason::Tick), BOOT, "UI first");
    t.slots[BOOT].state = State::Sleeping { until: u64::MAX, wake_on_input: true };
    assert_eq!(pick(t, BOOT, Reason::Yield), 3, "after the UI task, the next normal one");
    // Input wakes the UI task: it preempts at once, and the interrupted task resumes after it.
    t.slots[BOOT].state = State::Ready;
    assert_eq!(pick(t, 3, Reason::Input), BOOT, "input preempts for the UI task");
    t.slots[BOOT].state = State::Sleeping { until: u64::MAX, wake_on_input: true };
    assert_eq!(pick(t, BOOT, Reason::Yield), 3, "the preempted task gets the rest of its turn");
    assert_eq!(pick(t, 3, Reason::Input), 3, "input with the UI task asleep: stay");
    // A UI task that used a whole slice lets a normal one run, unless none is ready.
    t.slots[BOOT].state = State::Ready;
    assert_eq!(pick(t, BOOT, Reason::Tick), 3, "a busy UI task yields to the normal task whose turn it is");
    for i in [2, 3, 4] {
        t.slots[i].state = State::Sleeping { until: u64::MAX, wake_on_input: false };
    }
    assert_eq!(pick(t, BOOT, Reason::Tick), BOOT, "only the UI task is ready");
    t.slots[BOOT].state = State::Sleeping { until: u64::MAX, wake_on_input: true };
    assert_eq!(pick(t, BOOT, Reason::Yield), IDLE, "nothing ready");
    assert_eq!(pick(t, IDLE, Reason::Input), IDLE, "idle and still nothing ready");
    t.slots[3].state = State::Ready;
    assert_eq!(pick(t, IDLE, Reason::Input), 3, "input wakes the CPU from idle");

    // Fairness: three busy normal tasks and a UI task that wakes on every tick and goes back to
    // sleep at once. Each normal task gets a third of the ticks, and the UI task runs every tick.
    for i in [2, 3, 4] {
        t.slots[i].state = State::Ready;
    }
    let mut runs = [0u32; 5];
    let mut ui_runs = 0;
    let mut running = 2;
    for _ in 0..300 {
        t.slots[BOOT].state = State::Ready; // the tick wakes it
        let next = pick(t, running, Reason::Tick);
        assert_eq!(next, BOOT, "the woken UI task runs first");
        ui_runs += 1;
        t.slots[BOOT].state = State::Sleeping { until: u64::MAX, wake_on_input: true };
        running = pick(t, BOOT, Reason::Yield);
        runs[running] += 1;
    }
    assert_eq!(ui_runs, 300);
    assert_eq!(&runs[2..], &[100, 100, 100], "normal tasks share the CPU evenly");
    // A UI task that never sleeps still lets the others run every other slice.
    t.slots[BOOT].state = State::Ready;
    let mut normal = 0;
    let mut running = BOOT;
    for _ in 0..100 {
        running = pick(t, running, Reason::Tick);
        if running != BOOT {
            normal += 1;
        }
    }
    assert_eq!(normal, 50, "a busy UI task must not starve the others");
}
