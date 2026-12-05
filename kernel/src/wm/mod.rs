//! The windowed desktop: windows over a wallpaper, a taskbar, a compositor, the mouse pointer.
//!
//! `desktop` starts it in a graphics mode (`run.rs`); the text desktop (`desktop/`) stays as the
//! fallback. The task that runs it is the manager, as on the text desktop: the only code that
//! pumps input and draws the screen.
//!
//! * **Windows** are tasks' screens: every task started on the desktop gets one, and its screen
//!   is resized to the window's client area (`console::resize_screen`), so terminals, editors
//!   and programs run unchanged. The window table (`Desk`) belongs to the manager; other tasks
//!   reach it through `request`.
//! * **Drawing** (`compose.rs`): everything is composed into a back buffer in RAM, only the
//!   damaged rectangles, and copied to the framebuffer (`display::blit`). Screens note their
//!   changed cells (`console::take_damage`), the compositor draws those cells' glyphs.
//! * **Input** (`run.rs`): the desktop's own keys (`command`) are taken in `input::pump` through
//!   `intercept` and handled by the manager; every other key goes to the focused window's task.
//!   Every mouse event goes to the manager, which hit-tests the windows, keeps a press captured
//!   until the buttons are up, and hands client events (client-relative) to a task that holds a
//!   `mouse::grab`.
//! * **The look** (`ui.rs`): the wallpaper, the window chrome, the taskbar and the desktop's own
//!   controls. It draws through `Target` and answers hit tests and clicks with `Command`s.
//!
//! Lock order: console -> display (the manager holds no lock of its own while drawing).

pub mod compose;
pub mod context;
pub mod geom;
pub mod icons;
pub mod pointer;
pub mod run;
pub mod runbox;
pub mod selftest;
pub mod surface;
pub mod ui;
pub mod wallpaper;

use crate::input::{Key, Named, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use crate::sync::SpinLock;
use crate::task::MAX_TASKS;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use geom::{Frame, Metrics, Part, Placement};
use gfx::{Damage, Rect};

pub use run::run;

/// The windowed desktop runs.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// The desktop's own controls have the keyboard (a menu, the Alt+Tab list, a question): every
/// key goes to the manager.
static MODAL: AtomicBool = AtomicBool::new(false);
/// The desktop's size in pixels, for the mouse (width | height << 16).
static AREA: AtomicU32 = AtomicU32::new(0);

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Acquire)
}

/// The desktop's area in pixels, while it runs (where the mouse moves).
pub fn area() -> Option<(usize, usize)> {
    let a = AREA.load(Ordering::Acquire);
    (is_running() && a != 0).then(|| ((a & 0xFFFF) as usize, (a >> 16) as usize))
}

/// The desktop's own controls take every key while `on` (see `MODAL`).
pub fn set_modal(on: bool) {
    MODAL.store(on, Ordering::Release);
}

// --- Messages to the manager ---

/// Something for the manager to do, from any task.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    /// Show task `slot` in a window (opening one if it has none) and focus it. With a grid
    /// (columns, rows), sent right after spawning the task, its client gets that size instead
    /// of `DEFAULT_GRID` (also if the manager already opened the window at the default).
    Show(usize, Option<(usize, usize)>),
    /// Leave the desktop (asks first if windows are open, naming those with unsaved changes):
    /// the Start menu's entry.
    Leave,
    /// A Files window (task `slot`) asks for its context menu at (x, y), client pixels; the last
    /// is `context::files_flags`. The entry picked goes back to the window as a key.
    FilesMenu(usize, i32, i32, u8),
}

/// Input for the manager that `input::pump` took: the desktop's keys (and whether they came
/// from the PS/2 keyboard) and Alt being let go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Input {
    Key(Key, bool),
    AltUp,
}

const QUEUE: usize = 32;

struct Queues {
    requests: [Option<Request>; QUEUE],
    input: [Option<Input>; QUEUE],
}

static QUEUES: SpinLock<Queues> = SpinLock::new(Queues { requests: [None; QUEUE], input: [None; QUEUE] });

fn push<T: Copy>(list: &mut [Option<T>; QUEUE], item: T) {
    if let Some(free) = list.iter_mut().find(|i| i.is_none()) {
        *free = Some(item);
    }
}

fn take<T: Copy>(list: &mut [Option<T>; QUEUE]) -> Option<T> {
    let first = list[0].take()?;
    list.rotate_left(1);
    Some(first)
}

/// Asks the manager to do something (handled at its next step; dropped if 32 are waiting).
pub fn request(r: Request) {
    push(&mut QUEUES.lock().requests, r);
}

fn next_request() -> Option<Request> {
    take(&mut QUEUES.lock().requests)
}

fn next_input() -> Option<Input> {
    take(&mut QUEUES.lock().input)
}

/// Called by `input::pump` for every key while the desktop runs: takes the desktop's keys (and
/// all keys while its controls are open or no window is focused) for the manager. False: the
/// key goes to the focused window as usual.
pub fn intercept(key: Key, from_keyboard: bool) -> bool {
    if !is_running() {
        return false;
    }
    // With no window focused every key is the desktop's: one queue keeps them in order.
    let desktop_has_keys = crate::desktop::manager() == Some(crate::task::foreground());
    if !MODAL.load(Ordering::Acquire) && !desktop_has_keys && command(key).is_none() {
        return false;
    }
    push(&mut QUEUES.lock().input, Input::Key(key, from_keyboard));
    true
}

/// Called by `input::pump` when Alt is let go on the PS/2 keyboard.
pub fn alt_released() {
    if is_running() {
        push(&mut QUEUES.lock().input, Input::AltUp);
    }
}

// --- Closing a window ---

/// Per task: closing its window sends Ctrl-Q (the app's own quit, which asks about unsaved
/// changes) instead of closing the task.
static QUIT_BY_KEY: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];

/// While this lives, closing the current task's window (the X button, Alt+Q) sends it Ctrl-Q,
/// so it quits as it always does (an editor with unsaved changes warns, and a second close
/// quits). Without one, closing a window closes its task (`task::close`).
pub struct QuitByKey {
    slot: usize,
}

pub fn quit_by_key() -> QuitByKey {
    let slot = crate::task::current();
    if let Some(flag) = QUIT_BY_KEY.get(slot) {
        flag.store(true, Ordering::Release);
    }
    QuitByKey { slot }
}

impl QuitByKey {
    /// Says whether the app has unsaved changes now (call it whenever that may have changed,
    /// e.g. before every wait for a key). While it has, leaving the desktop, Restart and Shut
    /// down name its window in their question. An atomic: the manager reads it, no lock.
    pub fn set_unsaved(&self, unsaved: bool) {
        if let Some(flag) = UNSAVED.get(self.slot) {
            flag.store(unsaved, Ordering::Release);
        }
    }
}

impl Drop for QuitByKey {
    fn drop(&mut self) {
        forget(self.slot);
    }
}

/// Per task: its app said it has unsaved changes (`QuitByKey::set_unsaved`).
static UNSAVED: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];

/// Task `slot`'s app has unsaved changes.
pub fn has_unsaved(slot: usize) -> bool {
    UNSAVED.get(slot).is_some_and(|f| f.load(Ordering::Acquire))
}

/// The titles of the windows whose apps have unsaved changes, the most recently used first:
/// what the questions before leaving name.
pub fn unsaved_titles(desk: &Desk) -> Vec<String> {
    desk.mru.iter().filter_map(|&id| desk.get(id)).filter(|w| has_unsaved(w.slot)).map(|w| w.title.clone()).collect()
}

/// Task `slot` has no window behaviour any more (it ended, or the slot is reused).
pub fn forget(slot: usize) {
    if let Some(flag) = QUIT_BY_KEY.get(slot) {
        flag.store(false, Ordering::Release);
    }
    if let Some(flag) = UNSAVED.get(slot) {
        flag.store(false, Ordering::Release);
    }
}

/// Closes task `slot`'s window the way its app wants (see `QuitByKey`).
pub fn close_task(slot: usize) {
    if QUIT_BY_KEY.get(slot).is_some_and(|f| f.load(Ordering::Acquire)) {
        // It wakes at the next tick at the latest (`task::wait_input`).
        crate::input::push(slot, Key::Ctrl(b'q'));
    } else {
        crate::task::close(slot);
    }
}

// --- The desktop's keys ---

/// What a desktop key does. Every key in the spec's table is here, so it never reaches a
/// program; the manager does nothing yet for the ones of later milestones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    StartMenu,
    TaskView,
    /// Alt+Tab (and Alt+Shift+Tab backwards).
    Switch { back: bool },
    ShowDesktop,
    NewTerminal,
    Run,
    TaskManager,
    Close,
    Minimise,
    /// Alt+X: maximise, or restore a maximised window.
    MaximiseRestore,
    SnapLeft,
    SnapRight,
    FullScreen,
    WindowMenu,
    GoToDesktop(u8),
    PrevDesktop,
    NextDesktop,
    NewDesktop,
    SendToDesktop,
}

/// The desktop's keys: the Alt keys (Esc then the key on serial) and their Windows-style
/// aliases. Pure.
pub fn command(key: Key) -> Option<Command> {
    use Command::*;
    Some(match key {
        Key::Alt(b'\t') => Switch { back: false },
        Key::Alt(c) => match c.to_ascii_lowercase() {
            b's' => StartMenu,
            b'v' => TaskView,
            b'h' => ShowDesktop,
            b't' => NewTerminal,
            b'r' => Run,
            b'j' => TaskManager,
            b'q' => Close,
            b'm' => Minimise,
            b'x' => MaximiseRestore,
            b'[' => SnapLeft,
            b']' => SnapRight,
            b'f' => FullScreen,
            b' ' => WindowMenu,
            b'1'..=b'8' => GoToDesktop(c - b'0'),
            b',' => PrevDesktop,
            b'.' => NextDesktop,
            b'n' => NewDesktop,
            b'd' => SendToDesktop,
            _ => return None,
        },
        Key::Combo { key, mods } => match (key, mods & !MOD_SHIFT, mods & MOD_SHIFT != 0) {
            (Named::Win, 0, _) => StartMenu,
            (Named::Escape, MOD_CTRL, false) => StartMenu,
            (Named::Escape, MOD_CTRL, true) => TaskManager,
            (Named::Tab, MOD_WIN, _) => TaskView,
            (Named::Tab, MOD_ALT, true) => Switch { back: true },
            (Named::Char(b'd'), MOD_WIN, _) => ShowDesktop,
            (Named::Char(b'r'), MOD_WIN, _) => Run,
            (Named::F(4), MOD_ALT, _) => Close,
            (Named::F(11), 0, _) => FullScreen,
            (Named::Down, MOD_WIN, _) => Minimise,
            (Named::Up, MOD_WIN, _) => MaximiseRestore,
            (Named::Left, MOD_WIN, _) => SnapLeft,
            (Named::Right, MOD_WIN, _) => SnapRight,
            (Named::Left, m, _) if m == MOD_WIN | MOD_CTRL => PrevDesktop,
            (Named::Right, m, _) if m == MOD_WIN | MOD_CTRL => NextDesktop,
            (Named::Char(b'd'), m, _) if m == MOD_WIN | MOD_CTRL => NewDesktop,
            _ => return None,
        },
        _ => return None,
    })
}

// --- The window table ---

/// A window: a task's screen shown in a frame.
#[derive(Clone, Debug)]
pub struct Window {
    /// Never 0, never reused while the desktop runs.
    pub id: u32,
    /// The task whose screen this is: its slot, and its id (a slot is reused by a new task as
    /// soon as the old one is freed, the id never).
    pub slot: usize,
    pub task: u32,
    pub title: String,
    pub place: Placement,
    pub minimised: bool,
    /// The rectangle when `place` is `Normal` (kept while maximised, snapped or full screen).
    pub normal: Rect,
    /// The client shows text cells (every window in this milestone).
    pub cells: bool,
    /// Where the compositor last drew the cursor (row, column), to redraw that cell.
    pub cursor: Option<(usize, usize)>,
}

impl Window {
    pub fn frame(&self, m: &Metrics) -> Frame {
        geom::frame(m, self.place, self.normal, self.cells)
    }

    pub fn visible(&self) -> bool {
        !self.minimised
    }
}

/// The default client of a new window, in cells (the design's 80 x 25 terminal).
pub const DEFAULT_GRID: (usize, usize) = (80, 25);

/// All windows of the desktop, their order and the focus. Pure apart from the screen sizes,
/// which it lists in `grids` for the manager to apply (`console::resize_screen`).
pub struct Desk {
    pub m: Metrics,
    /// Bottom to top.
    pub windows: Vec<Window>,
    /// Window ids, most recently focused first (minimised ones too).
    pub mru: Vec<u32>,
    /// The window with the keyboard; `None`: the desktop itself.
    pub focused: Option<u32>,
    /// What must be drawn again.
    pub damage: Damage,
    /// Screens to resize: (task slot, columns, rows).
    pub grids: Vec<(usize, usize, usize)>,
    /// Windows that Alt+H minimised, to bring back.
    pub hidden_by_show_desktop: Vec<u32>,
    /// The windows, their order, focus, titles or states changed since the last frame: what
    /// shows them outside their frames (the taskbar) is drawn again (`ui::Ui::windows_changed`).
    pub changed: bool,
    next_id: u32,
    cascade: i32,
}

impl Desk {
    pub fn new(m: Metrics) -> Desk {
        let mut desk = Desk {
            m,
            windows: Vec::new(),
            mru: Vec::new(),
            focused: None,
            damage: Damage::new(),
            grids: Vec::new(),
            hidden_by_show_desktop: Vec::new(),
            changed: true,
            next_id: 1,
            cascade: 0,
        };
        desk.damage_all();
        desk
    }

    pub fn damage_all(&mut self) {
        self.damage.add(self.m.screen);
    }

    /// Marks a screen rectangle to be drawn again.
    pub fn damage(&mut self, r: Rect) {
        self.damage.add(r.intersect(&self.m.screen));
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.windows.iter().position(|w| w.id == id)
    }

    pub fn get(&self, id: u32) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// The window of the task with id `task`.
    pub fn by_task(&self, task: u32) -> Option<u32> {
        self.windows.iter().find(|w| w.task == task).map(|w| w.id)
    }

    pub fn focused_window(&self) -> Option<&Window> {
        self.focused.and_then(|id| self.get(id))
    }

    /// The task with the keyboard: the focused window's, or `manager` with none.
    pub fn keyboard_owner(&self, manager: usize) -> usize {
        self.focused_window().map_or(manager, |w| w.slot)
    }

    /// The topmost visible window is full screen (the taskbar is not drawn then).
    pub fn full_screen_on_top(&self) -> bool {
        self.windows.iter().rev().find(|w| w.visible()).is_some_and(|w| w.place == Placement::FullScreen)
    }

    fn damage_window(&mut self, at: usize) {
        let bounds = self.windows[at].frame(&self.m).bounds(&self.m);
        self.damage(bounds);
        self.changed = true;
    }

    /// Notes the screen size a window's client holds now.
    fn note_grid(&mut self, at: usize) {
        let w = &self.windows[at];
        if w.cells {
            let (cols, rows) = w.frame(&self.m).grid(&self.m);
            let slot = w.slot;
            self.grids.retain(|g| g.0 != slot);
            self.grids.push((slot, cols, rows));
        }
    }

    /// The client grid a new text window gets: `want`, made smaller to fit the work area.
    pub fn fit_grid(&self, want: (usize, usize)) -> (usize, usize) {
        let (w, h) = self.m.text_size(want);
        let (w, h) = geom::fit_size(&self.m, w, h, true);
        let grid = self.m.text_grid(w, h);
        (grid.0.min(want.0.max(1)), grid.1.min(want.1.max(1)))
    }

    /// Opens a window on the screen of task `task` (in `slot`), `grid` cells big (cut to fit), cascaded, on top
    /// and focused. Returns its id.
    pub fn open(&mut self, slot: usize, task: u32, title: &str, grid: (usize, usize)) -> u32 {
        let grid = self.fit_grid(grid);
        let (w, h) = geom::fit_size(&self.m, self.m.text_size(grid).0, self.m.text_size(grid).1, true);
        let (x, y, next) = geom::cascade(&self.m, self.cascade, w, h);
        self.cascade = next;
        let id = self.next_id;
        self.next_id += 1;
        self.windows.push(Window {
            id,
            slot,
            task,
            title: String::from(title),
            place: Placement::Normal,
            minimised: false,
            normal: geom::clamp_move(&self.m, Rect::new(x, y, w, h)),
            cells: true,
            cursor: None,
        });
        let at = self.windows.len() - 1;
        self.note_grid(at);
        self.mru.insert(0, id);
        self.focus(Some(id));
        id
    }

    /// The window is gone (its task ended). Focus moves to the most recent visible window.
    pub fn remove(&mut self, id: u32) {
        let Some(at) = self.index(id) else { return };
        self.damage_window(at);
        let w = self.windows.remove(at);
        self.grids.retain(|g| g.0 != w.slot);
        self.mru.retain(|&m| m != id);
        self.hidden_by_show_desktop.retain(|&m| m != id);
        if self.focused == Some(id) {
            self.focused = None;
            let next = self.next_focus();
            self.focus(next);
        }
    }

    /// The most recently used visible window, if any.
    pub fn next_focus(&self) -> Option<u32> {
        self.mru.iter().copied().find(|&id| self.get(id).is_some_and(|w| w.visible() && Some(id) != self.focused))
    }

    /// Gives `id` the keyboard (raising it, and bringing it back if minimised), or the desktop
    /// itself (`None`).
    pub fn focus(&mut self, id: Option<u32>) {
        let id = id.filter(|&id| self.index(id).is_some());
        if let Some(old) = self.focused.and_then(|old| self.index(old)) {
            self.damage_window(old);
        }
        self.focused = id;
        self.changed = true;
        let Some(id) = id else { return };
        self.mru.retain(|&m| m != id);
        self.mru.insert(0, id);
        if let Some(at) = self.index(id) {
            self.windows[at].minimised = false;
        }
        self.raise(id);
    }

    /// Puts a window on top.
    pub fn raise(&mut self, id: u32) {
        let Some(at) = self.index(id) else { return };
        let w = self.windows.remove(at);
        self.windows.push(w);
        let top = self.windows.len() - 1;
        self.damage_window(top);
    }

    pub fn minimise(&mut self, id: u32) {
        let Some(at) = self.index(id) else { return };
        self.damage_window(at);
        self.windows[at].minimised = true;
        if self.focused == Some(id) {
            let next = self.next_focus();
            self.focused = None;
            self.focus(next);
        }
    }

    /// Changes where a window is (maximised, snapped, normal ...).
    pub fn set_place(&mut self, id: u32, place: Placement) {
        let Some(at) = self.index(id) else { return };
        self.damage_window(at);
        self.windows[at].place = place;
        self.damage_window(at);
        self.note_grid(at);
    }

    /// Alt+X and the maximise button: maximise, or back to normal.
    pub fn toggle_maximise(&mut self, id: u32) {
        let place = self.get(id).map(|w| w.place);
        self.set_place(id, if place == Some(Placement::Maximised) { Placement::Normal } else { Placement::Maximised });
    }

    /// Alt+[ / Alt+]: snap to a half, or back to normal if it is already there.
    pub fn toggle_place(&mut self, id: u32, place: Placement) {
        let now = self.get(id).map(|w| w.place);
        self.set_place(id, if now == Some(place) { Placement::Normal } else { place });
    }

    /// Gives a normal, unminimised text window a client of `grid` cells (cut to fit), keeping
    /// its top-left corner: the size an app asked for when its window was already open.
    pub fn set_grid(&mut self, id: u32, grid: (usize, usize)) {
        let Some(w) = self.get(id) else { return };
        if w.place != Placement::Normal || w.minimised || !w.cells {
            return;
        }
        let (x, y) = (w.normal.x, w.normal.y);
        let (cw, ch) = self.m.text_size(self.fit_grid(grid));
        let (cw, ch) = geom::fit_size(&self.m, cw, ch, true);
        let r = geom::clamp_move(&self.m, Rect::new(x, y, cw, ch));
        self.set_normal(id, r);
    }

    /// Gives a normal window a new rectangle (moving or resizing it).
    pub fn set_normal(&mut self, id: u32, r: Rect) {
        let Some(at) = self.index(id) else { return };
        if self.windows[at].normal == r && self.windows[at].place == Placement::Normal {
            return;
        }
        self.damage_window(at);
        self.windows[at].normal = r;
        self.windows[at].place = Placement::Normal;
        self.damage_window(at);
        self.note_grid(at);
    }

    pub fn set_title(&mut self, id: u32, title: &str) {
        let Some(at) = self.index(id) else { return };
        if self.windows[at].title != title {
            self.windows[at].title = String::from(title);
            let f = self.windows[at].frame(&self.m);
            self.damage(f.title);
            self.changed = true;
        }
    }

    /// Alt+H: minimises every visible window and gives the desktop the keyboard; again brings
    /// them back.
    pub fn show_desktop(&mut self) {
        let visible: Vec<u32> = self.windows.iter().filter(|w| w.visible()).map(|w| w.id).collect();
        if visible.is_empty() {
            let back = core::mem::take(&mut self.hidden_by_show_desktop);
            for &id in back.iter() {
                if let Some(at) = self.index(id) {
                    self.windows[at].minimised = false;
                    self.damage_window(at);
                }
            }
            let top = back.iter().copied().find(|&id| self.mru.first() == Some(&id)).or(back.last().copied());
            self.focus(top);
        } else {
            for &id in &visible {
                let at = self.index(id).unwrap_or(0);
                self.damage_window(at);
                self.windows[at].minimised = true;
            }
            self.hidden_by_show_desktop = visible;
            self.focus(None);
        }
    }

    /// The topmost visible window at (`x`, `y`) and what is there.
    pub fn hit(&self, x: i32, y: i32) -> Option<(u32, Part)> {
        self.windows
            .iter()
            .rev()
            .filter(|w| w.visible())
            .find_map(|w| geom::hit_frame(&self.m, &w.frame(&self.m), x, y).map(|part| (w.id, part)))
    }

    /// A new screen size or scale: windows keep their place in u (and text windows their grid),
    /// made to fit and moved fully onto the work area; everything is drawn again.
    pub fn set_metrics(&mut self, m: Metrics) {
        let old = self.m;
        self.m = m;
        for at in 0..self.windows.len() {
            let w = &self.windows[at];
            let r = geom::rescale(w.normal, old.scale, m.scale);
            let (gw, gh) = if w.cells {
                let grid = old.text_grid(w.normal.w, w.normal.h);
                m.text_size(grid)
            } else {
                (r.w, r.h)
            };
            let (gw, gh) = geom::fit_size(&m, gw, gh, w.cells);
            self.windows[at].normal = geom::fit_inside(&m, Rect::new(r.x, r.y, gw, gh));
            self.note_grid(at);
        }
        self.damage.clear();
        self.damage_all();
        self.changed = true;
    }
}
