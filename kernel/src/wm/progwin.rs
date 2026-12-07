//! Windows of `.vex` programs: the part the desktop's manager and the program share.
//!
//! A program opens at most one window (the system calls are in `vexwin.rs`). A task runs one
//! program at a time, so its slot is the key: a slot has at most one program window, and
//! `serial` tells one window of a slot from the next. What the program draws goes into a back
//! buffer of its own (`vexwin`, touched only by the program's task); `present` copies it into the
//! front buffer here, which the compositor copies to the screen row by row (`copy_row`).
//!
//! The manager (`run.rs`) opens a window in its table for every `Open` slot, removes it when the
//! program closes it or ends (`Closing`, then `removed` frees the front), hands the program its
//! events (keys, the mouse, resizes, focus, close requests: `Queue`), and stops a program that
//! has not acted on a close request after `CLOSE_TICKS`. When the desktop ends, a window still
//! open (a background job's) is `Gone`: the program gets event `GONE` and later calls fail.
//!
//! Each slot's state has its own lock, held only for short copies (a row of the front, or at
//! most `STRIP` pixels of a present). Nothing under it reads or writes the program's memory, so
//! a bad pointer can never fault with a lock held. Lock order: a slot's lock is taken alone.

use crate::sync::SpinLock;
use crate::task::MAX_TASKS;
use crate::{heap, picture, pit};
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use gfx::Rect;

/// Events a window keeps until the program reads them.
pub const EVENTS: usize = 64;
/// Bytes of a window title kept.
pub const TITLE_MAX: usize = 64;
/// The most pixels `present` copies per hold of a slot's lock (about 0.1 ms in QEMU).
pub const STRIP: usize = 128 * 1024;
/// How long a program may ignore a close request before it is stopped as Ctrl-C does (2 s).
pub const CLOSE_TICKS: u64 = 2 * pit::TICK_HZ;
/// The largest window a program may ask for, a side in pixels.
pub const MAX_SIDE: usize = 4096;

// Event types (the record's first byte).
pub const KEY: u8 = 1;
pub const MOVE: u8 = 2;
pub const PRESS: u8 = 3;
pub const RELEASE: u8 = 4;
pub const WHEEL: u8 = 5;
pub const RESIZE: u8 = 6;
pub const FOCUS_IN: u8 = 7;
pub const FOCUS_OUT: u8 = 8;
pub const CLOSE: u8 = 9;
pub const GONE: u8 = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// No window.
    Free = 0,
    /// The program has a window (or the manager is about to open it).
    Open = 1,
    /// The program closed it or ended: the manager removes its window, then frees the front.
    Closing = 2,
    /// The desktop ended while it was open: no window; only `win_event` (the `GONE` event) and
    /// `win_close` still work.
    Gone = 3,
}

impl State {
    fn from(v: u64) -> State {
        match v & 0xFF {
            1 => State::Open,
            2 => State::Closing,
            3 => State::Gone,
            _ => State::Free,
        }
    }
}

/// One event, as the program reads it: a 16-byte record (`bytes`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Event {
    pub kind: u8,
    /// The button pressed or let go: 1 left, 2 right, 4 middle.
    pub button: u8,
    /// The buttons held after the event (the same bits).
    pub held: u8,
    /// The pointer in client pixels (mouse events).
    pub x: i16,
    pub y: i16,
    /// The key code (`read_key`'s codes), the wheel's steps (an i32: negative away from the
    /// user), or the new client size (w | h << 16).
    pub data: u32,
    /// `uptime_ms` when it happened (the low 32 bits).
    pub time: u32,
}

impl Event {
    pub fn new(kind: u8) -> Event {
        Event { kind, time: pit::uptime_ms() as u32, ..Event::default() }
    }

    /// The record: +0 type, +1 button, +2 buttons held, +3 0, +4 x (i16), +6 y (i16), +8 data
    /// (u32), +12 time (u32), little-endian.
    pub fn bytes(&self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0] = self.kind;
        b[1] = self.button;
        b[2] = self.held;
        b[4..6].copy_from_slice(&self.x.to_le_bytes());
        b[6..8].copy_from_slice(&self.y.to_le_bytes());
        b[8..12].copy_from_slice(&self.data.to_le_bytes());
        b[12..16].copy_from_slice(&self.time.to_le_bytes());
        b
    }
}

/// A window's events, oldest first. Fixed size, so the manager never allocates for it. A move
/// right after a move with the same buttons replaces it, and a resize right after a resize, so a
/// slow program sees the newest position and size; when it is full the oldest event goes.
pub struct Queue {
    events: [Event; EVENTS],
    head: usize,
    len: usize,
}

impl Queue {
    pub const fn new() -> Queue {
        Queue { events: [Event { kind: 0, button: 0, held: 0, x: 0, y: 0, data: 0, time: 0 }; EVENTS], head: 0, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn push(&mut self, e: Event) {
        if self.len > 0 {
            let last = &mut self.events[(self.head + self.len - 1) % EVENTS];
            let same_move = e.kind == MOVE && last.kind == MOVE && last.held == e.held;
            if same_move || (e.kind == RESIZE && last.kind == RESIZE) {
                *last = e;
                return;
            }
        }
        if self.len == EVENTS {
            self.head = (self.head + 1) % EVENTS;
            self.len -= 1;
        }
        self.events[(self.head + self.len) % EVENTS] = e;
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<Event> {
        if self.len == 0 {
            return None;
        }
        let e = self.events[self.head];
        self.head = (self.head + 1) % EVENTS;
        self.len -= 1;
        Some(e)
    }
}

struct Shared {
    state: State,
    serial: u32,
    /// The id of the task that opened it.
    task: u32,
    title: [u8; TITLE_MAX],
    title_len: usize,
    /// The client size asked for, and whether the user may resize the window.
    want: (usize, usize),
    fixed: bool,
    /// The client's size now (the manager's), what `win_info` says.
    client: (usize, usize),
    focused: bool,
    minimised: bool,
    /// On the desktop that is shown.
    here: bool,
    /// What the window shows: the last present, `fw` x `fh`.
    front: alloc::vec::Vec<u32>,
    fw: usize,
    fh: usize,
    /// What changed in the front since the manager last looked (front pixels).
    dirty: Rect,
    queue: Queue,
    /// When the first close request not acted on was sent (ticks).
    close_at: Option<u64>,
    /// The program was told to stop for ignoring it.
    stopping: bool,
}

impl Shared {
    const EMPTY: Shared = Shared {
        state: State::Free,
        serial: 0,
        task: 0,
        title: [0; TITLE_MAX],
        title_len: 0,
        want: (0, 0),
        fixed: false,
        client: (0, 0),
        focused: false,
        minimised: false,
        here: false,
        front: alloc::vec::Vec::new(),
        fw: 0,
        fh: 0,
        dirty: Rect::EMPTY,
        queue: Queue::new(),
        close_at: None,
        stopping: false,
    };

    fn is(&self, serial: u32, state: State) -> bool {
        self.serial == serial && self.state == state
    }

    /// Sets the state, and its lock-free copy.
    fn set_state(&mut self, slot: usize, state: State) {
        self.state = state;
        STATE[slot].store((self.serial as u64) << 8 | state as u64, Ordering::Release);
    }

    fn push(&mut self, e: Event) {
        self.queue.push(e);
    }

    /// Takes the front out (to be freed after the lock is let go) and forgets what it showed.
    fn take_front(&mut self) -> alloc::vec::Vec<u32> {
        self.fw = 0;
        self.fh = 0;
        self.dirty = Rect::EMPTY;
        core::mem::take(&mut self.front)
    }
}

static SLOTS: [SpinLock<Shared>; MAX_TASKS] = [const { SpinLock::new(Shared::EMPTY) }; MAX_TASKS];
/// Per slot: serial << 8 | state, readable without the lock (every drawing call checks it).
static STATE: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];
/// Per slot: the program's window has the keyboard (set by the manager, read by `input::route`).
static KEYS: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// Per slot: the running program opened a window (for the toast when it ends with an error).
static HAD_WINDOW: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// How many windows the desktop's table holds (the manager publishes it), for `win_open`.
static WINDOWS: AtomicU64 = AtomicU64::new(0);

/// `a` and `b` as one rectangle, either of which may be empty.
fn join(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        b
    } else if b.is_empty() {
        a
    } else {
        a.union(&b)
    }
}

/// The state and serial of slot `slot`'s window, without its lock.
pub fn state(slot: usize) -> (State, u32) {
    match STATE.get(slot) {
        Some(s) => {
            let v = s.load(Ordering::Acquire);
            (State::from(v), (v >> 8) as u32)
        }
        None => (State::Free, 0),
    }
}

pub fn is_open(slot: usize, serial: u32) -> bool {
    state(slot) == (State::Open, serial)
}

// --- The program's side (`vexwin.rs`) ---

/// Why `open` refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    NoDesktop,
    AlreadyOpen,
    TooManyWindows,
}

/// Opens slot `slot`'s window for task `task`: `title`, a client of `want` pixels, `front` (the
/// front buffer, `want` in size, black). Returns its serial. A window closed or gone before is
/// replaced; one still open is refused.
pub fn open(slot: usize, task: u32, title: &[u8], want: (usize, usize), fixed: bool, front: alloc::vec::Vec<u32>) -> Result<u32, Refused> {
    let Some(lock) = SLOTS.get(slot) else { return Err(Refused::AlreadyOpen) };
    let mut s = lock.lock();
    if s.state == State::Open {
        return Err(Refused::AlreadyOpen);
    }
    // (checked under the lock: `desktop_ended` takes it after the desktop stopped running, so a
    // window is either refused here or seen there)
    if !super::is_running() {
        return Err(Refused::NoDesktop);
    }
    if WINDOWS.load(Ordering::Acquire) as usize >= super::MAX_WINDOWS {
        return Err(Refused::TooManyWindows);
    }
    let old = core::mem::replace(&mut s.front, front);
    s.serial = s.serial.wrapping_add(1);
    s.task = task;
    let n = title.len().min(TITLE_MAX);
    s.title = [0; TITLE_MAX];
    for (d, &c) in s.title.iter_mut().zip(&title[..n]) {
        *d = if (0x20..0x7F).contains(&c) { c } else { b'?' };
    }
    s.title_len = n;
    s.want = want;
    s.fixed = fixed;
    s.client = want;
    s.fw = want.0;
    s.fh = want.1;
    s.focused = false;
    s.minimised = false;
    s.here = true;
    s.dirty = Rect::new(0, 0, want.0 as i32, want.1 as i32);
    s.queue.clear();
    s.close_at = None;
    s.stopping = false;
    s.set_state(slot, State::Open);
    let serial = s.serial;
    drop(s);
    drop(old);
    HAD_WINDOW[slot].store(true, Ordering::Release);
    Ok(serial)
}

/// The program closes its window (or it ended): the manager removes it. True if it had one.
pub fn close(slot: usize) -> bool {
    let Some(lock) = SLOTS.get(slot) else { return false };
    let mut s = lock.lock();
    let old = match s.state {
        State::Open => {
            // the front stays until the window is gone from the screen
            s.queue.clear();
            s.set_state(slot, State::Closing);
            None
        }
        State::Gone => {
            s.queue.clear();
            s.set_state(slot, State::Free);
            Some(s.take_front())
        }
        _ => return false,
    };
    drop(s);
    drop(old);
    if KEYS[slot].load(Ordering::Acquire) {
        KEYS[slot].store(false, Ordering::Release);
    }
    true
}

/// The client's size and `win_info`'s flags (1 focused, 2 minimised, 4 on the desktop shown), if
/// the window is open.
pub fn info(slot: usize, serial: u32) -> Option<((usize, usize), u8)> {
    let s = SLOTS.get(slot)?.lock();
    s.is(serial, State::Open).then(|| (s.client, s.focused as u8 | (s.minimised as u8) << 1 | (s.here as u8) << 2))
}

pub fn set_title(slot: usize, serial: u32, title: &[u8]) -> bool {
    let Some(lock) = SLOTS.get(slot) else { return false };
    let mut s = lock.lock();
    if !s.is(serial, State::Open) {
        return false;
    }
    let n = title.len().min(TITLE_MAX);
    for (d, &c) in s.title.iter_mut().zip(&title[..n]) {
        *d = if (0x20..0x7F).contains(&c) { c } else { b'?' };
    }
    s.title_len = n;
    true
}

/// The next event of an open or gone window. `Err(())`: the window is neither (or `serial` is
/// old).
pub fn next_event(slot: usize, serial: u32) -> Result<Option<Event>, ()> {
    let Some(lock) = SLOTS.get(slot) else { return Err(()) };
    let mut s = lock.lock();
    if s.serial != serial || !matches!(s.state, State::Open | State::Gone) {
        return Err(());
    }
    let e = s.queue.pop();
    if e.is_none() && s.state == State::Gone {
        return Err(());
    }
    Ok(e)
}

/// Shows the back buffer `back` (`bw` x `bh`) in the window: the rows of `r` (clipped), or all
/// of it when its size differs from what the window showed so far (the front is made again at
/// the new size, if the heap holds it beside the reserve). False if the window is not open or
/// there was no memory.
pub fn present(slot: usize, serial: u32, back: &[u32], bw: usize, bh: usize, r: Rect) -> bool {
    let Some(lock) = SLOTS.get(slot) else { return false };
    let Some(n) = bw.checked_mul(bh).filter(|&n| n <= back.len()) else { return false };
    let resized = {
        let s = lock.lock();
        if !s.is(serial, State::Open) {
            return false;
        }
        (s.fw, s.fh) != (bw, bh) || s.front.len() != n
    };
    if resized {
        if !picture::fits(n.saturating_mul(4)) {
            return false;
        }
        let Some(mut front) = heap::try_with_capacity::<u32>(n) else { return false };
        front.extend_from_slice(&back[..n]);
        let mut s = lock.lock();
        if !s.is(serial, State::Open) {
            drop(s);
            return false;
        }
        let was = Rect::new(0, 0, s.fw as i32, s.fh as i32);
        let old = core::mem::replace(&mut s.front, front);
        s.fw = bw;
        s.fh = bh;
        s.dirty = join(s.dirty, join(was, Rect::new(0, 0, bw as i32, bh as i32)));
        drop(s);
        drop(old);
        return true;
    }
    let r = r.intersect(&Rect::new(0, 0, bw as i32, bh as i32));
    if r.is_empty() {
        return true;
    }
    let (x, w) = (r.x as usize, r.w as usize);
    let per_hold = (STRIP / w).max(1);
    let mut y = r.y as usize;
    let end = (r.y + r.h) as usize;
    while y < end {
        let stop = (y + per_hold).min(end);
        let mut s = lock.lock();
        if !s.is(serial, State::Open) || (s.fw, s.fh) != (bw, bh) || s.front.len() != n {
            return false;
        }
        for row in y..stop {
            let at = row * bw + x;
            s.front[at..at + w].copy_from_slice(&back[at..at + w]);
        }
        s.dirty = join(s.dirty, Rect::new(x as i32, y as i32, w as i32, (stop - y) as i32));
        drop(s);
        y = stop;
    }
    true
}

/// The running program in task `slot` ended: its window (if any) closes, and the return value
/// says whether it had opened one in this run (the caller shows a toast for an error).
pub fn program_ended(slot: usize) -> bool {
    close(slot);
    HAD_WINDOW.get(slot).is_some_and(|f| f.swap(false, Ordering::AcqRel))
}

/// The window's title, for a toast.
pub fn last_title(slot: usize) -> String {
    let Some(lock) = SLOTS.get(slot) else { return String::new() };
    let s = lock.lock();
    let mut buf = [0u8; TITLE_MAX];
    let n = s.title_len.min(TITLE_MAX);
    buf[..n].copy_from_slice(&s.title[..n]);
    drop(s);
    String::from(core::str::from_utf8(&buf[..n]).unwrap_or(""))
}

/// Task `slot` ended (or its slot is reused): everything goes, also after `kill -f`.
pub fn forget(slot: usize) {
    let Some(lock) = SLOTS.get(slot) else { return };
    let mut s = lock.lock();
    s.queue.clear();
    s.close_at = None;
    s.stopping = false;
    s.set_state(slot, State::Free);
    let old = s.take_front();
    drop(s);
    drop(old);
    KEYS[slot].store(false, Ordering::Release);
    HAD_WINDOW[slot].store(false, Ordering::Release);
}

// --- The manager's side (`run.rs`) ---

/// What the manager needs to know of a slot's window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Snap {
    pub slot: usize,
    pub task: u32,
    pub serial: u32,
    pub state: State,
    pub want: (usize, usize),
    pub fixed: bool,
}

pub fn snap(slot: usize) -> Option<Snap> {
    if state(slot).0 == State::Free {
        return None;
    }
    let s = SLOTS.get(slot)?.lock();
    (s.state != State::Free).then_some(Snap { slot, task: s.task, serial: s.serial, state: s.state, want: s.want, fixed: s.fixed })
}

/// The window's title as the program set it.
pub fn title(slot: usize, serial: u32) -> Option<String> {
    let s = SLOTS.get(slot)?.lock();
    if s.serial != serial {
        return None;
    }
    let mut buf = [0u8; TITLE_MAX];
    let n = s.title_len.min(TITLE_MAX);
    buf[..n].copy_from_slice(&s.title[..n]);
    drop(s);
    Some(String::from(core::str::from_utf8(&buf[..n]).unwrap_or("")))
}

/// The manager's window for (`slot`, `serial`) is gone from its table: a closed window's front
/// is freed.
pub fn removed(slot: usize, serial: u32) {
    let Some(lock) = SLOTS.get(slot) else { return };
    let mut s = lock.lock();
    if !s.is(serial, State::Closing) {
        return;
    }
    s.set_state(slot, State::Free);
    let old = s.take_front();
    drop(s);
    drop(old);
}

/// The manager could not open the window (its table is full): the program is told it is gone.
pub fn refuse(slot: usize, serial: u32) {
    let Some(lock) = SLOTS.get(slot) else { return };
    let mut s = lock.lock();
    if !s.is(serial, State::Open) {
        return;
    }
    s.push(Event::new(GONE));
    s.set_state(slot, State::Gone);
    let old = s.take_front();
    drop(s);
    drop(old);
}

/// Tells the program the client's size and whether the window is focused, minimised and on
/// the desktop shown; a new size and a focus change are events too.
pub fn follow(slot: usize, serial: u32, client: (usize, usize), focused: bool, minimised: bool, here: bool) {
    let Some(lock) = SLOTS.get(slot) else { return };
    let mut s = lock.lock();
    if !s.is(serial, State::Open) {
        return;
    }
    if s.client != client {
        s.client = client;
        let mut e = Event::new(RESIZE);
        e.data = (client.0 as u32 & 0xFFFF) | (client.1 as u32 & 0xFFFF) << 16;
        s.push(e);
    }
    if s.focused != focused {
        s.focused = focused;
        s.push(Event::new(if focused { FOCUS_IN } else { FOCUS_OUT }));
    }
    s.minimised = minimised;
    s.here = here;
}

/// Hands the window an event (the mouse).
pub fn push(slot: usize, serial: u32, e: Event) {
    let Some(lock) = SLOTS.get(slot) else { return };
    let mut s = lock.lock();
    if s.is(serial, State::Open) {
        s.push(e);
    }
}

/// The window's close button or Alt+Q: the program gets `CLOSE` and has `CLOSE_TICKS` to act.
pub fn request_close(slot: usize, serial: u32) {
    let Some(lock) = SLOTS.get(slot) else { return };
    let mut s = lock.lock();
    if s.is(serial, State::Open) {
        s.push(Event::new(CLOSE));
        if s.close_at.is_none() {
            s.close_at = Some(pit::ticks());
        }
    }
}

/// Whether slot `slot`'s open window ignored a close request for `CLOSE_TICKS` by `now` (true
/// once: the manager then stops the program).
pub fn overdue(slot: usize, serial: u32, now: u64) -> bool {
    let Some(lock) = SLOTS.get(slot) else { return false };
    let mut s = lock.lock();
    let due = s.is(serial, State::Open) && !s.stopping && s.close_at.is_some_and(|t| now >= t.saturating_add(CLOSE_TICKS));
    if due {
        s.stopping = true;
    }
    due
}

/// What changed in the front since the last call (front pixels).
pub fn take_dirty(slot: usize, serial: u32) -> Rect {
    let Some(lock) = SLOTS.get(slot) else { return Rect::EMPTY };
    let mut s = lock.lock();
    if s.serial != serial {
        return Rect::EMPTY;
    }
    core::mem::replace(&mut s.dirty, Rect::EMPTY)
}

/// Copies up to `out.len()` pixels of row `y` of the window's front from column `x`; returns
/// how many (0 past its edges, or if the window is not on the screen any more).
pub fn copy_row(slot: usize, serial: u32, x: usize, y: usize, out: &mut [u32]) -> usize {
    let Some(lock) = SLOTS.get(slot) else { return 0 };
    let s = lock.lock();
    if s.serial != serial || !matches!(s.state, State::Open | State::Closing) || y >= s.fh || x >= s.fw {
        return 0;
    }
    let n = out.len().min(s.fw - x);
    let at = y * s.fw + x;
    match s.front.get(at..at + n) {
        Some(row) => {
            out[..n].copy_from_slice(row);
            n
        }
        None => 0,
    }
}

/// The manager's table holds `n` windows.
pub fn set_window_count(n: usize) {
    WINDOWS.store(n as u64, Ordering::Release);
}

/// The desktop ended: a window still open (a background job's) is gone, and its program is
/// told; a closing one is freed.
pub fn desktop_ended() {
    for (slot, lock) in SLOTS.iter().enumerate() {
        let mut s = lock.lock();
        let old = match s.state {
            State::Open => {
                s.push(Event::new(GONE));
                s.set_state(slot, State::Gone);
                Some(s.take_front())
            }
            State::Closing => {
                s.set_state(slot, State::Free);
                Some(s.take_front())
            }
            _ => None,
        };
        drop(s);
        drop(old);
        KEYS[slot].store(false, Ordering::Release);
    }
    WINDOWS.store(0, Ordering::Release);
}

// --- Keys (`input::route`) ---

/// The keyboard goes to task `slot`'s program window (`None`: to no program window).
pub fn set_keys(slot: Option<usize>) {
    for (i, flag) in KEYS.iter().enumerate() {
        let on = Some(i) == slot;
        if flag.load(Ordering::Relaxed) != on {
            flag.store(on, Ordering::Release);
        }
    }
}

/// If task `slot`'s program window has the keyboard, the key goes to it as an event (true).
pub fn take_key(slot: usize, key: crate::input::Key) -> bool {
    if !KEYS.get(slot).is_some_and(|f| f.load(Ordering::Acquire)) {
        return false;
    }
    let (state, serial) = state(slot);
    if state != State::Open {
        return false;
    }
    if matches!(key, crate::input::Key::Mouse(_) | crate::input::Key::Close) {
        return true;
    }
    let mut e = Event::new(KEY);
    e.data = crate::program::key_code(key) as u32;
    push(slot, serial, e);
    true
}

// --- Toasts for programs that ended badly ---

static TOASTS: SpinLock<alloc::vec::Vec<(String, String)>> = SpinLock::new(alloc::vec::Vec::new());

/// A program that had a window ended with an error: the desktop shows `title`: `text`.
pub fn push_toast(title: String, text: String) {
    let mut t = TOASTS.lock();
    if t.len() >= 8 {
        t.remove(0);
    }
    t.push((title, text));
}

/// The toasts waiting, oldest first.
pub fn take_toasts() -> alloc::vec::Vec<(String, String)> {
    core::mem::take(&mut *TOASTS.lock())
}

/// Self-test of the event queue and the record: order, the moves and resizes that replace the
/// one before, the oldest going when it is full, the bytes. Pure; panics on failure.
pub fn check_queue() {
    let ev = |kind: u8, held: u8, data: u32| Event { kind, held, data, ..Event::default() };
    let mut q = Queue::new();
    assert_eq!(q.pop(), None);
    q.push(ev(KEY, 0, 97));
    q.push(ev(MOVE, 0, 1));
    q.push(ev(MOVE, 0, 2));
    assert_eq!(q.len(), 2, "a move replaces the move before it");
    q.push(ev(MOVE, 1, 3));
    assert_eq!(q.len(), 3, "not with other buttons held");
    q.push(ev(RESIZE, 0, 4));
    q.push(ev(RESIZE, 0, 5));
    q.push(ev(CLOSE, 0, 0));
    let got: alloc::vec::Vec<(u8, u32)> = core::iter::from_fn(|| q.pop()).map(|e| (e.kind, e.data)).collect();
    assert_eq!(got, [(KEY, 97), (MOVE, 2), (MOVE, 3), (RESIZE, 5), (CLOSE, 0)]);
    // full: the oldest go
    for i in 0..EVENTS as u32 + 5 {
        q.push(ev(KEY, 0, i));
    }
    assert_eq!(q.len(), EVENTS);
    assert_eq!(q.pop().map(|e| e.data), Some(5));
    q.clear();
    assert_eq!(q.pop(), None);
    let e = Event { kind: PRESS, button: 1, held: 1, x: -2, y: 300, data: 0x1234_5678, time: 0x0A0B_0C0D };
    assert_eq!(e.bytes(), [3, 1, 1, 0, 0xFE, 0xFF, 0x2C, 0x01, 0x78, 0x56, 0x34, 0x12, 0x0D, 0x0C, 0x0B, 0x0A]);
}
