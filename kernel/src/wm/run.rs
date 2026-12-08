//! The windowed desktop's manager: starting it (picking a graphics mode, or saying why it
//! cannot), its loop (input, windows following tasks, drawing), and leaving it.
//!
//! The manager is the task that ran `desktop`. Each step it handles requests from other tasks
//! (`super::request`), pumps input (keys for a window go straight to its task; the desktop's
//! keys and every mouse event come here), notices display and theme changes, opens and removes
//! windows as tasks start and end (and as `.vex` programs open and close theirs, `progwin`),
//! collects the cells that changed on the windows' screens, and composes a frame if anything
//! changed. Then it sleeps until the next tick or input.

use super::compose::{Compositor, ConsoleCells, Painter};
use super::effects::{self, Effect, Kind};
use super::geom::{self, Metrics, Part, Placement};
use super::pointer::{self, Shape};
use super::progwin;
use super::taskview::Thumb;
use super::ui::{Action, Held, Hit, Ui};
use super::{command, Command, Desk, Input, Request, DEFAULT_GRID};
use crate::display::{self, Request as Mode, MAX_COLS, MAX_ROWS};
use crate::input::{self, Key, Named, MOD_ALT, MOD_SHIFT};
use crate::mouse::{self, Action as MouseAction, Button};
use crate::shell::CmdError;
use crate::vga::Screen;
use crate::{console, heap, pit, task};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use gfx::Rect;

/// Test hook: `desktop` falls back to the text desktop as if no graphics mode could be set.
pub static FORCE_FALLBACK: AtomicBool = AtomicBool::new(false);

/// Memory the desktop needs besides its two screen-sized buffers (the back buffer and room for
/// a wallpaper): window screens, task stacks.
const SPARE: usize = 8 * 1024 * 1024;
/// The heap's own reserve (as `picture::fits`).
const RESERVE: usize = 512 * 1024;
/// How long leaving waits for windows' tasks to close before ending them.
const CLOSE_WAIT_MS: u64 = 2000;
/// Window titles follow their tasks' names this often (ticks).
const TITLE_TICKS: u64 = 25;
/// New Task View thumbnails are made for at most this long per round (ticks).
const THUMB_BATCH_TICKS: u64 = 5;

/// Memory the desktop needs at `w` x `h` pixels.
pub fn needs(w: usize, h: usize) -> usize {
    w.saturating_mul(h).saturating_mul(8).saturating_add(SPARE)
}

fn free_for_desktop() -> usize {
    heap::largest_free().saturating_sub(RESERVE)
}

fn mib(bytes: usize) -> usize {
    bytes.div_ceil(1024 * 1024)
}

/// A pixel depth the compositor can copy to.
fn depth_ok(bpp: u32) -> bool {
    matches!(bpp, 15 | 16 | 24 | 32)
}

/// Picks the graphics mode and switches to it (for this session only: nothing is saved).
/// Returns the mode to put back when leaving (`None`: it stays), or why no mode can be used.
fn pick_mode() -> Result<Option<Mode>, String> {
    let current = display::mode();
    if let Mode::Graphics { width, height, scale } = current.request {
        let m = Metrics::new(width as i32, height as i32, scale);
        if m.big_enough() && depth_ok(current.bpp) {
            if needs(width as usize, height as usize) > free_for_desktop() {
                return Err(memory_message(width, height));
            }
            return Ok(None);
        }
    }
    let scale = display::last_scale();
    let (modes, ..) = display::vbe_modes();
    let listed = |w: u32, h: u32| modes.iter().any(|m| (m.width, m.height) == (w, h) && depth_ok(m.bpp));
    let mut sizes: Vec<(u32, u32)> = Vec::new();
    if let Some((w, h)) = display::preferred_resolution().filter(|&(w, h)| w <= 1920 && h <= 1080 && listed(w, h)) {
        sizes.push((w, h));
    }
    sizes.extend([(1024, 768), (800, 600)]);
    let mut short_of_memory = None;
    for (w, h) in sizes {
        let scale = if Metrics::new(w as i32, h as i32, scale).big_enough() { scale } else { 100 };
        let exact = match display::plan(w, h) {
            Ok(display::Plan::Vbe(m)) => (m.width, m.height) == (w, h) && depth_ok(m.bpp),
            Ok(display::Plan::Direct { .. }) => true,
            Err(_) => false,
        };
        if !exact {
            continue;
        }
        if needs(w as usize, h as usize) > free_for_desktop() {
            short_of_memory.get_or_insert((w, h));
            continue;
        }
        if console::set_display(Mode::Graphics { width: w, height: h, scale }).is_ok() {
            if depth_ok(display::mode().bpp) {
                return Ok(Some(current.request));
            }
            let _ = console::set_display(current.request);
        }
    }
    Err(match short_of_memory {
        Some((w, h)) => memory_message(w, h),
        None => String::from("no graphics mode of at least 800x600 can be set"),
    })
}

fn memory_message(w: u32, h: u32) -> String {
    format!(
        "not enough memory: needs {} MiB, {} MiB free",
        mib(needs(w as usize, h as usize)),
        mib(free_for_desktop())
    )
}

/// What a mouse press started on: it gets every event until the buttons are up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Capture {
    /// A window's client: events go to its task.
    Client(u32),
    /// Dragging a title bar: the window's rectangle and the pointer at the start.
    Move { id: u32, start: Rect, x: i32, y: i32 },
    /// Dragging an edge or corner.
    Resize { id: u32, edges: u8, start: Rect, x: i32, y: i32 },
    /// A title-bar button, which acts when let go over it.
    Button(u32, Part),
    /// One of the desktop's own controls (`ui.rs`).
    Ui(Hit, Button),
    /// The wallpaper, or a part that does nothing.
    Nothing,
}

/// What the y/n question is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asking {
    Leave,
}

pub struct Manager {
    me: usize,
    pub desk: Desk,
    pub ui: Ui,
    comp: Compositor,
    /// The display the compositor is built for.
    fb: display::Desk,
    /// `display::generation` when the desk was last laid out.
    generation: u64,
    /// The mode to put back when leaving.
    old_mode: Option<Mode>,
    /// The manager's own screen (the shell), put back when leaving.
    saved: Option<Box<Screen>>,
    capture: Option<Capture>,
    /// The pointer's shape (from what it is over).
    shape: Shape,
    asking: Option<Asking>,
    double: mouse::DoubleClick,
    titles_due: u64,
    /// The task whose program window has the keyboard (`progwin::set_keys`).
    keys_to: Option<usize>,
    /// The effect playing (`effects.rs`), and how the desktop looked after the last step.
    fx: Option<Effect>,
    prev: Prev,
    /// When the window being resized with the mouse last changed size.
    resized_at: u64,
    pub quit: bool,
}

/// While a window with a pixel layer (paint, gview, the 3D demo) is resized with the mouse, it
/// keeps its old picture (cut or padded) and gets its new size only when the pointer has
/// rested this long, or the button is let go: drawing it at every size on the way is slow.
const RESIZE_REST_MS: u64 = 500;

/// How the desktop looked after the last step: what the effects compare with.
#[derive(Default)]
struct Prev {
    valid: bool,
    current: usize,
    view: bool,
    wins: Vec<PrevWin>,
}

struct PrevWin {
    id: u32,
    bounds: Rect,
    shown: bool,
}

/// Runs the windowed desktop until the user leaves it. Errors say why it could not start (the
/// caller then starts the text desktop).
pub fn run() -> Result<(), String> {
    let mut manager = Manager::start()?;
    while !manager.quit {
        manager.step();
        task::wait_input();
    }
    manager.leave();
    Ok(())
}

impl Manager {
    /// Starts the desktop: the graphics mode, the buffers, the console's windowed mode. On an
    /// error nothing has changed.
    pub fn start() -> Result<Manager, String> {
        if FORCE_FALLBACK.load(Ordering::Relaxed) {
            return Err(String::from("the graphics desktop is turned off for a test"));
        }
        let font = display::font_box().ok_or("the video BIOS gave no font")?;
        let me = task::current();
        let saved = console::snapshot(me);
        // Screens stop drawing before the mode changes, so the shell's text never flashes up
        // in the new mode.
        console::set_windowed(true, DEFAULT_GRID, me);
        let undo = |old_mode: Option<Mode>, e: String| {
            if let Some(old) = old_mode {
                let _ = console::set_display(old);
            }
            display::set_windowed(false);
            console::set_windowed(false, DEFAULT_GRID, me);
            e
        };
        let old_mode = match pick_mode() {
            Ok(old) => old,
            Err(e) => return Err(undo(None, e)),
        };
        let Some(fb) = display::desk() else { return Err(undo(old_mode, String::from("no graphics mode"))) };
        let m = Metrics::new(fb.width as i32, fb.height as i32, fb.scale);
        let cursor = crate::theme::current().cursor;
        let painter = Painter::new(font, m.cell, display::palette(), cursor, fb.scale);
        let Some(comp) = Compositor::new(fb.width, fb.height, painter) else {
            return Err(undo(old_mode, memory_message(fb.width as u32, fb.height as u32)));
        };
        let desk = Desk::new(m);
        let (cols, rows) = desk.fit_grid(DEFAULT_GRID);
        console::set_new_grid(cols, rows);
        super::AREA.store(fb.width as u32 | (fb.height as u32) << 16, Ordering::Release);
        super::set_modal(false);
        while super::next_input().is_some() || super::next_request().is_some() {}
        crate::desktop::enter(me, true);
        // no wallpaper result from an earlier session (the first step makes it)
        super::wallpaper::forget();
        super::RUNNING.store(true, Ordering::Release);
        task::set_foreground(me);
        task::rename(me, "desktop");
        task::set_priority(me, task::Priority::Ui);
        input::clear_queue(me);
        display::set_windowed(true);
        // What a serial terminal shows while no window has the keyboard.
        console::clear();
        crate::println!("VexOS desktop. Esc then t opens a terminal, Esc then Tab switches windows,");
        crate::println!("Ctrl-Q leaves the desktop.");
        mouse::refresh();
        Ok(Manager {
            me,
            desk,
            ui: Ui::new(),
            comp,
            fb,
            generation: display::generation(),
            old_mode,
            saved,
            capture: None,
            shape: Shape::Arrow,
            asking: None,
            double: mouse::DoubleClick::new(),
            titles_due: 0,
            keys_to: None,
            fx: None,
            prev: Prev::default(),
            resized_at: 0,
            quit: false,
        })
    }

    /// One round: requests, input, display and task changes, then a frame if anything changed.
    pub fn step(&mut self) {
        while let Some(r) = super::next_request() {
            self.request(r);
        }
        // Reading keys pumps all input: keys for windows go to them, the desktop's own to
        // `super::intercept`'s queue, mouse events here.
        while let Some(key) = input::try_read_key() {
            if let Key::Mouse(event) = key {
                self.mouse(event);
            }
        }
        while let Some(i) = super::next_input() {
            match i {
                Input::Key(key, from_keyboard) => self.key(key, from_keyboard),
                Input::AltUp => self.alt_up(),
            }
        }
        self.follow_display();
        self.follow_tasks();
        self.collect_damage();
        self.ui.tick(&mut self.desk);
        self.ui.follow_eye(&mut self.desk, pit::uptime_ms());
        self.refresh_taskview();
        self.desk.publish();
        self.apply_grids();
        self.follow_focus();
        self.tell_programs();
        // Free ended tasks only now, after their windows went.
        task::reap();
        if self.fx.is_some() {
            self.effect_step();
        } else if !self.start_effect() {
            self.compose();
        }
        self.note_prev();
    }

    // --- Effects (M7) ---

    /// Ends the effect playing: the real picture is composed again at once.
    fn end_effect(&mut self) {
        if let Some(fx) = self.fx.take() {
            self.desk.damage(fx.region);
            self.compose();
        }
    }

    /// Composes what changed without drawing it on the screen (an effect's end picture).
    fn compose_silent(&mut self) {
        let pointer = mouse::pointer().map(|(x, y)| (x, y, self.shape));
        self.comp.frame(&mut self.desk, &self.ui, &mut ConsoleCells, pointer, &mut |_, _, _| true);
    }

    fn note_prev(&mut self) {
        let m = self.desk.m;
        let screen = Rect::new(0, 0, self.comp.w as i32, self.comp.h as i32);
        self.prev.valid = self.generation != u64::MAX;
        self.prev.current = self.desk.current;
        self.prev.view = self.ui.taskview.is_some();
        self.prev.wins.clear();
        for w in &self.desk.windows {
            let bounds = w.frame(&m).bounds(&m).intersect(&screen);
            self.prev.wins.push(PrevWin { id: w.id, bounds, shown: self.desk.shown(w) });
        }
    }

    /// If the step changed what the screen shows in a way that has an effect, plays it:
    /// takes the picture before (the back buffer still holds it), composes the change without
    /// drawing it, takes the picture after, and starts the film. True if it did (the first frame
    /// is on the screen); false if nothing is to be animated, or the memory is short (the
    /// change is then instant).
    fn start_effect(&mut self) -> bool {
        let level = crate::theme::current().effects;
        if level == effects::Level::Off || !self.prev.valid || self.generation == u64::MAX || self.comp.w == 0 {
            return false;
        }
        let m = self.desk.m;
        let screen = Rect::new(0, 0, self.comp.w as i32, self.comp.h as i32);
        let work = m.work().intersect(&screen);
        let view = self.ui.taskview.is_some();
        let (kind, region, ms) = if view != self.prev.view {
            let kind = Kind::Sprite { win: work, to: effects::scaled(work, 95), appear: view };
            (kind, work, effects::VIEW_MS)
        } else if self.desk.current != self.prev.current {
            if !level.cube() {
                return false;
            }
            (Kind::Cube { dir: if self.desk.current > self.prev.current { 1 } else { -1 } }, work, effects::CUBE_MS)
        } else if !level.windows() {
            return false;
        } else {
            match self.window_change(screen) {
                Some(x) => x,
                None => return false,
            }
        };
        if !Effect::possible(kind, region) {
            return false;
        }
        let Some(a) = effects::snapshot(self.comp.back(), self.comp.w, region) else { return false };
        self.compose_silent();
        let Some(b) = effects::snapshot(self.comp.back(), self.comp.w, region) else {
            // the change is composed but not shown: show it
            self.desk.damage(region);
            self.compose();
            return true;
        };
        match Effect::new(kind, region, a, b, pit::uptime_ms(), ms) {
            Some(fx) => {
                self.fx = Some(fx);
                self.effect_step();
            }
            None => {
                self.desk.damage(region);
                self.compose();
            }
        }
        true
    }

    /// The first window that opened, closed, was minimised or restored since the last step: its
    /// effect, region (the window's and, for a fly, its button's) and time.
    fn window_change(&self, screen: Rect) -> Option<(Kind, Rect, u64)> {
        let m = self.desk.m;
        let ids = self.desk.ids_on(self.desk.current);
        let button = |id: u32| -> Option<Rect> {
            let at = ids.iter().position(|&i| i == id)?;
            self.ui.bar_layout(&self.desk, m.screen, ids.len()).button(at)
        };
        // closed
        for p in &self.prev.wins {
            if p.shown && self.desk.get(p.id).is_none() {
                let kind = Kind::Sprite { win: p.bounds, to: effects::scaled(p.bounds, effects::POP_PERCENT), appear: false };
                return Some((kind, p.bounds, effects::WINDOW_MS));
            }
        }
        for w in &self.desk.windows {
            let now_shown = self.desk.shown(w);
            let bounds = w.frame(&m).bounds(&m).intersect(&screen);
            match self.prev.wins.iter().find(|p| p.id == w.id) {
                // opened
                None if now_shown => {
                    let kind = Kind::Sprite { win: bounds, to: effects::scaled(bounds, effects::POP_PERCENT), appear: true };
                    return Some((kind, bounds, effects::WINDOW_MS));
                }
                // minimised or restored: it flies to or from its button
                Some(p) if p.shown != now_shown && w.desktop == self.desk.current => {
                    let btn = button(w.id)?.intersect(&screen);
                    if btn.is_empty() {
                        return None;
                    }
                    let win = if now_shown { bounds } else { p.bounds };
                    let to = Rect::new(btn.x + btn.w / 2 - win.w / 16, btn.y, (win.w / 8).max(4), (win.h / 8).max(4));
                    let region = win.union(&to).intersect(&screen);
                    return Some((Kind::Sprite { win, to, appear: now_shown }, region, effects::FLY_MS));
                }
                _ => {}
            }
        }
        None
    }

    /// One frame of the effect playing, or its end.
    fn effect_step(&mut self) {
        let now = pit::uptime_ms();
        let pointer = mouse::pointer().map(|(x, y)| (x, y, self.shape));
        let fb_gen = self.fb.fb_gen;
        let Manager { fx, comp, .. } = self;
        let Some(e) = fx.as_mut() else { return };
        if e.done(now) {
            self.end_effect();
            return;
        }
        e.frame(now);
        let region = e.region;
        let ok = comp.present_region(region, e.pixels(), pointer, &mut |buf, pitch, r| display::blit(fb_gen, buf, pitch, r));
        display::present(fb_gen);
        // a frame that took over 100 ms, or a framebuffer that changed, ends the film
        if !ok || pit::uptime_ms().saturating_sub(now) > effects::SLOW_MS {
            if !ok {
                self.generation = u64::MAX;
            }
            self.end_effect();
        }
    }

    fn request(&mut self, r: Request) {
        match r {
            Request::Show(slot, _) if slot == self.me => self.desk.focus(None),
            Request::Show(slot, grid) => {
                // (a job detached again since it asked would lose the window at once)
                if !task::is_alive(slot) || (task::is_job(slot) && !task::is_attached(slot)) {
                    return;
                }
                let task = task::id_of(slot);
                let id = match self.desk.by_task(task) {
                    // `follow_tasks` may have opened it already, at the default size.
                    Some(id) => {
                        if let Some(grid) = grid {
                            self.desk.set_grid(id, grid);
                        }
                        id
                    }
                    None => self.open(slot, task, grid.unwrap_or(DEFAULT_GRID)),
                };
                self.desk.focus(Some(id));
            }
            Request::Leave => self.ask_leave(),
            Request::FilesMenu(slot, x, y, flags) => self.ui.files_menu(&mut self.desk, slot, x, y, flags),
        }
    }

    fn open(&mut self, slot: usize, task: u32, grid: (usize, usize)) -> u32 {
        self.desk.open(slot, task, &task::name_of(slot), grid)
    }

    // --- Keys ---

    fn key(&mut self, key: Key, from_keyboard: bool) {
        // a key ends an effect at once, with the final picture
        self.end_effect();
        if self.ui.question.is_some() {
            if let Some(yes) = self.ui.question_key(&mut self.desk, key) {
                self.answer(yes);
            }
            return;
        }
        if self.ui.switcher.is_some() {
            self.switcher_key(key);
            return;
        }
        // An open menu or a move by keys takes its keys first.
        if let Some(action) = self.ui.key(&mut self.desk, key) {
            self.ui_action(action);
            return;
        }
        match command(key) {
            Some(c) => self.command(c, from_keyboard),
            None if self.desk.focused.is_none() => self.desktop_key(key),
            None => {}
        }
    }

    /// A key while no window has the keyboard (the wallpaper and its icons).
    fn desktop_key(&mut self, key: Key) {
        if key == Key::Ctrl(b'q') {
            self.ask_leave();
        } else {
            self.ui.desktop_key(&mut self.desk, key);
        }
    }

    fn command(&mut self, c: Command, from_keyboard: bool) {
        let focused = self.desk.focused;
        match (c, focused) {
            (Command::Switch { back }, _) => self.switch(back, from_keyboard),
            (Command::NewTerminal, _) => {
                if let Err(CmdError::Message(e)) = crate::desktop::open_terminal("/") {
                    crate::println!("error: {e}");
                }
            }
            (Command::ShowDesktop, _) => self.desk.show_desktop(),
            (Command::Close, Some(id)) => self.close(id),
            (Command::Minimise, Some(id)) => self.desk.minimise(id),
            (Command::MaximiseRestore, Some(id)) => self.desk.toggle_maximise(id),
            (Command::SnapLeft, Some(id)) => self.desk.toggle_place(id, Placement::Left),
            (Command::SnapRight, Some(id)) => self.desk.toggle_place(id, Placement::Right),
            (Command::FullScreen, Some(id)) => self.desk.toggle_place(id, Placement::FullScreen),
            (Command::StartMenu, _) => self.ui.toggle_start(&mut self.desk, true),
            (Command::TaskView, _) => self.ui.toggle_taskview(&mut self.desk),
            (Command::GoToDesktop(_) | Command::PrevDesktop | Command::NextDesktop | Command::NewDesktop, _) => {
                self.ui.desktop_command(&mut self.desk, c)
            }
            (Command::SendToDesktop, Some(id)) => self.ui.start_send(&mut self.desk, id),
            (Command::WindowMenu, Some(id)) => self.ui.open_menu(&mut self.desk, id, None),
            (Command::Run, _) => self.ui.toggle_run(&mut self.desk),
            (Command::TaskManager, _) => {
                if let Err(CmdError::Message(e)) = crate::desktop::launch::open_task_manager() {
                    crate::println!("error: {e}");
                }
            }
            _ => {}
        }
    }

    /// Closes a window the way its app quits (see `super::close_task`); a program's own window
    /// asks the program (`progwin::request_close`), which is stopped if it does not act on it.
    fn close(&mut self, id: u32) {
        match self.desk.get(id) {
            Some(w) => match w.program {
                Some(serial) => progwin::request_close(w.slot, serial),
                None => super::close_task(w.slot),
            },
            None => {}
        }
    }

    // --- Alt+Tab ---

    fn switch(&mut self, back: bool, from_keyboard: bool) {
        // the windows of this desktop only (the Task View reaches the others)
        let list = self.desk.mru_on(self.desk.current);
        if list.is_empty() {
            return;
        }
        let first = if self.desk.focused.is_some() { 1 } else { 0 };
        if list.len() == 1 || !from_keyboard {
            let at = if back { list.len() - 1 } else { first.min(list.len() - 1) };
            self.desk.focus(Some(list[at]));
            return;
        }
        let at = if back { list.len() - 1 } else { first };
        self.ui.set_switcher(&mut self.desk, Some((list, at)));
        super::set_modal(true);
        self.make_switcher_thumbs();
    }

    fn switcher_key(&mut self, key: Key) {
        let Some((list, at)) = self.ui.switcher.clone() else { return };
        let len = list.len().max(1);
        let at = match key {
            Key::Alt(b'\t') | Key::Char(b'\t') | Key::Right | Key::Down => (at + 1) % len,
            Key::Combo { key: Named::Tab, mods } if mods == MOD_ALT | MOD_SHIFT => (at + len - 1) % len,
            Key::Left | Key::Up => (at + len - 1) % len,
            Key::Enter => return self.end_switch(true),
            Key::Escape => return self.end_switch(false),
            _ => at,
        };
        self.ui.set_switcher(&mut self.desk, Some((list, at)));
    }

    fn alt_up(&mut self) {
        if self.ui.switcher.is_some() {
            self.end_switch(true);
        }
    }

    fn end_switch(&mut self, go: bool) {
        let chosen = self.ui.switcher.as_ref().and_then(|(list, at)| list.get(*at).copied());
        self.ui.set_switcher(&mut self.desk, None);
        super::set_modal(self.ui.modal());
        if go {
            self.desk.focus(chosen);
        }
    }

    // --- Leaving ---

    fn ask_leave(&mut self) {
        // A background job's window is not closed, only taken away.
        let n = self.desk.windows.iter().filter(|w| !task::is_job(w.slot)).count();
        if n == 0 {
            self.quit = true;
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        // Windows with unsaved changes are named: y closes them anyway, n goes back to save.
        let text = self.ui.leaving_question(&self.desk, "Leave", format!("Close {n} window{s} and leave? (y/n)"));
        self.asking = Some(Asking::Leave);
        self.ui.ask(&mut self.desk, text);
        super::set_modal(true);
    }

    fn answer(&mut self, yes: bool) {
        self.ui.unask(&mut self.desk);
        super::set_modal(self.ui.modal());
        match self.asking.take() {
            Some(Asking::Leave) => self.quit |= yes,
            // The look's own questions (Restart, Shut down).
            None => self.ui.answered(yes),
        }
    }

    /// Leaves the desktop: closes every window's task, puts the old mode and the shell's screen
    /// back.
    pub fn leave(mut self) {
        self.close_all();
        super::RUNNING.store(false, Ordering::Release);
        // a background job's program window is gone (its program is told), the job runs on
        progwin::desktop_ended();
        super::forget_desktops();
        super::wallpaper::forget();
        super::set_modal(false);
        super::AREA.store(0, Ordering::Release);
        task::set_priority(self.me, task::Priority::Normal);
        // The mode first (the console still leaves the screens alone), then the screens.
        if let Some(old) = self.old_mode {
            if console::set_display(old).is_err() {
                let _ = console::set_display(Mode::Text { rows50: false });
            }
        }
        drop(self.comp);
        display::set_windowed(false);
        console::set_windowed(false, DEFAULT_GRID, self.me);
        crate::desktop::exit(self.me);
        task::set_foreground(self.me);
        task::rename(self.me, "shell");
        input::clear_queue(self.me);
        mouse::refresh();
        console::set_cursor_visible(true);
        match self.saved {
            Some(screen) => console::restore(self.me, &screen),
            None => console::clear(),
        }
    }

    /// Closes every window's task. Background jobs run on: they lose a window `fg` gave them.
    fn close_all(&mut self) {
        let others = |me: usize| -> Vec<usize> {
            task::list().iter().filter(|t| t.slot != me && t.kind == task::Kind::Window).map(|t| t.slot).collect()
        };
        for t in task::list().iter().filter(|t| t.kind == task::Kind::Job) {
            task::detach(t.slot);
        }
        for slot in others(self.me) {
            task::close(slot);
        }
        let start = pit::uptime_ms();
        while pit::uptime_ms() - start < CLOSE_WAIT_MS {
            task::reap();
            if others(self.me).is_empty() {
                break;
            }
            pit::sleep_ms(10);
        }
        for slot in others(self.me) {
            task::kill(slot);
        }
        task::reap();
    }

    // --- The mouse ---

    /// A mouse event: the windows and the controls act on it, then the look follows it
    /// (hover and pressed looks, menus, icon drags, snapping) with what the press held.
    fn mouse(&mut self, event: mouse::Event) {
        if !matches!(event.action, mouse::Action::Move) {
            self.end_effect();
        }
        let before = self.held();
        self.mouse_core(event);
        let held = self.held().or(before);
        self.ui.pointer(&mut self.desk, event, held);
    }

    /// What the press holds, for the look.
    fn held(&self) -> Option<Held> {
        Some(match self.capture? {
            Capture::Client(id) => Held::Window(id, Part::Client),
            Capture::Move { id, start, .. } => Held::Move { id, start },
            Capture::Resize { id, .. } => Held::Window(id, Part::Edge(0)),
            Capture::Button(id, part) => Held::Window(id, part),
            Capture::Ui(hit, _) => Held::Ui(hit),
            Capture::Nothing => Held::Other,
        })
    }

    fn mouse_core(&mut self, event: mouse::Event) {
        let (x, y) = (event.x as i32, event.y as i32);
        if let Some(capture) = self.capture {
            self.captured(capture, event);
            if event.buttons == 0 {
                self.capture = None;
                self.shape = self.shape_at(x, y);
            }
            return;
        }
        self.shape = self.shape_at(x, y);
        let MouseAction::Down(button) = event.action else {
            // Moves and the wheel without a press: only a client that wants them.
            if let Some((id, Part::Client)) = self.desk.hit(x, y).filter(|_| self.ui.hit(&self.desk, x, y).is_none()) {
                self.to_client(id, event);
            }
            return;
        };
        let capture = if let Some(hit) = self.ui.hit(&self.desk, x, y) {
            Capture::Ui(hit, button)
        } else if let Some((id, part)) = self.desk.hit(x, y) {
            if self.desk.focused != Some(id) {
                self.desk.focus(Some(id));
            }
            let start = self.desk.get(id).map_or(Rect::EMPTY, |w| w.normal);
            match (part, button) {
                (Part::Client, _) => {
                    // The first click in a window focuses it and is delivered too.
                    self.to_client(id, event);
                    Capture::Client(id)
                }
                (Part::Title, Button::Left) => {
                    if self.double.press(id as usize, pit::ticks()) {
                        self.desk.toggle_maximise(id);
                        Capture::Nothing
                    } else {
                        Capture::Move { id, start, x, y }
                    }
                }
                (Part::Edge(edges), Button::Left) => Capture::Resize { id, edges, start, x, y },
                (Part::Minimise | Part::Maximise | Part::Close, Button::Left) => Capture::Button(id, part),
                _ => Capture::Nothing,
            }
        } else {
            // The wallpaper: the desktop itself gets the keyboard.
            self.desk.focus(None);
            Capture::Nothing
        };
        if !matches!(capture, Capture::Move { .. }) {
            self.double.reset();
        }
        self.capture = Some(capture);
    }

    fn captured(&mut self, capture: Capture, event: mouse::Event) {
        let (x, y) = (event.x as i32, event.y as i32);
        let released = event.buttons == 0;
        match capture {
            Capture::Client(id) => self.to_client(id, event),
            Capture::Move { id, start, x: x0, y: y0 } => {
                if event.action != MouseAction::Move || (x, y) == (x0, y0) {
                    return;
                }
                let Some(w) = self.desk.get(id) else { return };
                let m = self.desk.m;
                let start = if w.place == Placement::Normal {
                    start
                } else {
                    // Dragging a maximised or snapped window: back to its own size, under the
                    // pointer at the same place across its title bar.
                    let f = w.frame(&m);
                    let across = (x0 - f.outer.x) as i64 * w.normal.w as i64 / f.outer.w.max(1) as i64;
                    let r = Rect::new(x0 - across as i32, f.outer.y, w.normal.w, w.normal.h);
                    self.capture = Some(Capture::Move { id, start: r, x: x0, y: y0 });
                    r
                };
                self.desk.set_normal(id, geom::clamp_move(&m, start.translate(x - x0, y - y0)));
            }
            Capture::Resize { id, edges, start, x: x0, y: y0 } => {
                if event.action == MouseAction::Move {
                    let cells = self.desk.get(id).is_some_and(|w| w.cells);
                    let r = geom::resize(&self.desk.m, start, edges, x - x0, y - y0, cells);
                    self.desk.set_normal(id, r);
                    self.resized_at = pit::uptime_ms();
                }
            }
            Capture::Button(id, part) => {
                if !released {
                    return;
                }
                let over = self.desk.hit(x, y) == Some((id, part));
                match part {
                    _ if !over => {}
                    Part::Minimise => self.desk.minimise(id),
                    Part::Maximise => self.desk.toggle_maximise(id),
                    Part::Close => self.close(id),
                    _ => {}
                }
            }
            Capture::Ui(hit, button) => {
                if released && self.ui.hit(&self.desk, x, y) == Some(hit) {
                    let action = self.ui.click(&mut self.desk, hit, button);
                    self.ui_action(action);
                }
            }
            Capture::Nothing => {}
        }
    }

    fn ui_action(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Command(c) => self.command(c, false),
            Action::Taskbar(id) => {
                let minimised = self.desk.get(id).is_some_and(|w| w.minimised);
                if self.desk.focused == Some(id) && !minimised {
                    self.desk.minimise(id);
                } else {
                    self.desk.focus(Some(id));
                }
            }
            Action::Close(id) => self.close(id),
            Action::Answer(yes) => self.answer(yes),
        }
    }

    /// Hands a mouse event to a window's task, relative to its client area, if it holds a
    /// `mouse::grab`; a program's window always gets it, as an event.
    fn to_client(&self, id: u32, event: mouse::Event) {
        let Some(w) = self.desk.get(id) else { return };
        if w.program.is_none() && !mouse::wants_events(w.slot) {
            return;
        }
        let c = w.frame(&self.desk.m).client;
        let x = (event.x as i32 - c.x).clamp(0, (c.w - 1).max(0));
        let y = (event.y as i32 - c.y).clamp(0, (c.h - 1).max(0));
        if let Some(serial) = w.program {
            progwin::push(w.slot, serial, program_event(event, x, y));
            return;
        }
        input::push(w.slot, Key::Mouse(mouse::Event { x: x as u16, y: y as u16, ..event }));
    }

    fn shape_at(&self, x: i32, y: i32) -> Shape {
        if let Some(Capture::Resize { edges, .. }) = self.capture {
            return pointer::for_part(Some(Part::Edge(edges)));
        }
        if self.ui.hit(&self.desk, x, y).is_some() {
            return Shape::Arrow;
        }
        pointer::for_part(self.desk.hit(x, y).map(|(_, part)| part))
    }

    // --- Following the display and the tasks ---

    /// A new display mode or theme: lay everything out again and draw it all.
    fn follow_display(&mut self) {
        let generation = display::generation();
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        self.fx = None;
        let Some(fb) = display::desk() else {
            // Text mode under the desktop (refused by `display`): nothing can be drawn.
            self.quit = true;
            return;
        };
        self.comp.p.set_palette(display::palette());
        self.comp.p.cursor = crate::theme::current().cursor;
        if (fb.width, fb.height, fb.scale) != (self.fb.width, self.fb.height, self.fb.scale) {
            if (fb.width, fb.height) != (self.comp.w, self.comp.h) && !self.comp.resize(fb.width, fb.height) {
                crate::println!("error: not enough memory for the desktop at {}x{}", fb.width, fb.height);
                self.quit = true;
                return;
            }
            let m = Metrics::new(fb.width as i32, fb.height as i32, fb.scale);
            self.comp.p.set_cell(m.cell);
            self.comp.p.scale = fb.scale;
            self.desk.set_metrics(m);
            super::AREA.store(fb.width as u32 | (fb.height as u32) << 16, Ordering::Release);
            let (cols, rows) = self.desk.fit_grid(DEFAULT_GRID);
            console::set_new_grid(cols, rows);
        }
        self.fb = fb;
        // pixel layers follow the new cell size or colors (the apps draw their pixels again)
        console::fit_surfaces();
        self.desk.damage_all();
    }

    /// Opens windows for new tasks (and jobs that `fg` attached), removes the windows of tasks
    /// that ended (and of jobs detached again), keeps titles.
    fn follow_tasks(&mut self) {
        let tasks = task::list();
        let keep = |slot: usize, id: u32| {
            tasks.iter().any(|t| t.slot == slot && t.id == id && t.state != task::State::Dead && t.wants_window())
        };
        let gone: Vec<(u32, usize)> = self
            .desk
            .windows
            .iter()
            .filter(|w| w.program.is_none() && !keep(w.slot, w.task))
            .map(|w| (w.id, w.slot))
            .collect();
        for (id, slot) in gone {
            // The flag belongs to the slot: a new task there must not inherit it.
            if !tasks.iter().any(|t| t.slot == slot && t.state != task::State::Dead) {
                super::forget(slot);
            }
            self.desk.remove(id);
        }
        let me = self.me;
        for t in tasks.iter().filter(|t| t.slot != me && t.state != task::State::Dead && t.wants_window()) {
            if self.desk.by_task(t.id).is_none() {
                self.open(t.slot, t.id, DEFAULT_GRID);
            }
        }
        self.follow_programs(&tasks);
        if pit::ticks() >= self.titles_due {
            self.titles_due = pit::ticks() + TITLE_TICKS;
            for t in &tasks {
                if let Some(id) = self.desk.by_task(t.id) {
                    if self.desk.get(id).is_some_and(|w| w.title != t.name) {
                        self.desk.set_title(id, &t.name);
                    }
                }
            }
            let programs: Vec<(u32, usize, u32)> =
                self.desk.windows.iter().filter_map(|w| Some((w.id, w.slot, w.program?))).collect();
            for (id, slot, serial) in programs {
                if let Some(title) = progwin::title(slot, serial) {
                    self.desk.set_title(id, &title);
                }
            }
        }
        progwin::set_window_count(self.desk.windows.len());
    }

    /// Programs' own windows: removes those the program closed (or whose task ended) and opens
    /// those it opened. The table holds `MAX_WINDOWS`: a window beyond it is refused, and the
    /// program is told it is gone.
    fn follow_programs(&mut self, tasks: &[task::Info]) {
        let alive = |slot: usize, id: u32| tasks.iter().any(|t| t.slot == slot && t.id == id && t.state != task::State::Dead);
        let gone: Vec<(u32, usize, u32)> = self
            .desk
            .windows
            .iter()
            .filter_map(|w| {
                let serial = w.program?;
                (!alive(w.slot, w.task) || !progwin::is_open(w.slot, serial)).then_some((w.id, w.slot, serial))
            })
            .collect();
        for (id, slot, serial) in gone {
            self.desk.remove(id);
            progwin::removed(slot, serial);
        }
        for slot in 0..task::MAX_TASKS {
            let Some(s) = progwin::snap(slot) else { continue };
            let shown = self.desk.by_program(slot, s.serial).is_some();
            match s.state {
                progwin::State::Open if !shown && alive(slot, s.task) => {
                    if self.desk.windows.len() >= super::MAX_WINDOWS {
                        progwin::refuse(slot, s.serial);
                        continue;
                    }
                    let title = progwin::title(slot, s.serial).unwrap_or_default();
                    self.desk.open_program(slot, s.task, s.serial, &title, s.want, s.fixed);
                }
                // closed before it was ever shown
                progwin::State::Closing if !shown => progwin::removed(slot, s.serial),
                _ => {}
            }
        }
    }

    /// Tells every program window its client size and state (a change is an event), gives the
    /// keyboard to a focused one, and stops a program that ignored a close request for 2 s, as
    /// Ctrl-C would.
    fn tell_programs(&mut self) {
        let m = self.desk.m;
        let now = pit::ticks();
        let mut keys = None;
        for w in &self.desk.windows {
            let Some(serial) = w.program else { continue };
            let c = w.frame(&m).client;
            let focused = self.desk.focused == Some(w.id);
            if focused {
                keys = Some(w.slot);
            }
            let here = w.desktop == self.desk.current;
            progwin::follow(w.slot, serial, (c.w.max(0) as usize, c.h.max(0) as usize), focused, w.minimised, here);
            if progwin::overdue(w.slot, serial, now) && crate::program::is_running_in(w.slot) {
                task::request_break(w.slot);
            }
        }
        if keys != self.keys_to {
            self.keys_to = keys;
            progwin::set_keys(keys);
        }
    }

    /// The keyboard goes to the focused window's task (or the manager), and serial mirrors it.
    fn follow_focus(&mut self) {
        let owner = self.desk.keyboard_owner(self.me);
        if task::foreground() != owner {
            task::set_foreground(owner);
            console::show(owner);
        }
    }

    /// The cells that changed on the visible windows' screens, and their cursors.
    fn collect_damage(&mut self) {
        let m = self.desk.m;
        let (cw, ch) = m.cell;
        for at in 0..self.desk.windows.len() {
            let w = &self.desk.windows[at];
            if let Some(serial) = w.program.filter(|_| self.desk.shown(w)) {
                // a program's window: what it presented since
                let c = w.frame(&m).client;
                let r = progwin::take_dirty(w.slot, serial);
                if !r.is_empty() {
                    self.desk.damage(r.translate(c.x, c.y).intersect(&c));
                }
                continue;
            }
            if !self.desk.shown(w) || !w.cells {
                continue;
            }
            let (slot, client, old) = (w.slot, w.frame(&m).client, w.cursor);
            let desk = &mut self.desk;
            if console::has_surface(slot) {
                // A pixel window: its layer takes the cells, and says what changed in it.
                console::sync_pixels(slot, |x, y, w, h| desk.damage(Rect::new(client.x + x, client.y + y, w, h)));
                continue;
            }
            let cursor = console::take_damage(slot, |row, c0, c1| {
                desk.damage(Rect::new(client.x + c0 as i32 * cw, client.y + row as i32 * ch, (c1 - c0) as i32 * cw, ch));
            });
            if cursor != old {
                for (row, col) in [old, cursor].into_iter().flatten() {
                    desk.damage(Rect::new(client.x + col as i32 * cw, client.y + row as i32 * ch, cw, ch));
                }
                desk.windows[at].cursor = cursor;
            }
        }
    }

    // --- Thumbnails ---

    /// A picture of window `id`'s client, scaled to fit `pw` x `ph` pixels (the shape kept, the
    /// rest the content colour). The client is drawn at its own size into a scratch buffer
    /// first, then scaled by area averaging; both buffers are allocated fallibly and must leave
    /// `picture::fits`' reserve (a thumbnail is a want: the scratch of a big window is megabytes,
    /// and other tasks run while it is held), `None` when they do not (the card then shows a
    /// placeholder). A window that is hidden (minimised or on another desktop) has its pixel
    /// layer brought up to date first.
    fn make_thumb(&mut self, id: u32, pw: usize, ph: usize) -> Option<Thumb> {
        let at = self.desk.windows.iter().position(|w| w.id == id)?;
        let m = self.desk.m;
        let (slot, client, shown, program) = {
            let w = &self.desk.windows[at];
            (w.slot, w.frame(&m).client, self.desk.shown(w), w.program.is_some())
        };
        let (cw, ch) = (client.w.max(0) as usize, client.h.max(0) as usize);
        if cw == 0 || ch == 0 || pw == 0 || ph == 0 {
            return None;
        }
        // (a program's window is its front buffer, always current; the slot's layer is its
        // terminal's)
        if !program && console::has_surface(slot) {
            if shown {
                // what the layer says changed is on the screen: it is drawn again
                let desk = &mut self.desk;
                console::sync_pixels(slot, |x, y, w, h| desk.damage(Rect::new(client.x + x, client.y + y, w, h)));
            } else {
                console::sync_pixels(slot, |_, _, _, _| {});
            }
        }
        let (n, k) = (cw.checked_mul(ch)?, pw.checked_mul(ph)?);
        if !crate::picture::fits(n.checked_add(k)?.checked_mul(4)?) {
            return None;
        }
        let mut scratch = heap::try_vec(n, 0u32)?;
        self.comp.render_client(&self.desk.windows[at], &mut ConsoleCells, &mut scratch, cw, ch);
        let mut px = heap::try_vec(k, 0u32)?;
        let view = gfx::View::new(&scratch, cw, ch, cw)?;
        gfx::ui::wallpaper::render(gfx::ui::wallpaper::Mode::Fit, &view, pw, ph, self.ui.thumb_background(), &mut px).then_some(Thumb { w: pw, h: ph, px })
    }

    /// The Task View's thumbnails: the cards on show get one when it opens or the layout
    /// changes (as many as about 50 ms allows per round, the rest in the next rounds, with
    /// placeholders meanwhile), and then one is made again each round, about every 250 ms for
    /// each window, but spaced so that this takes at most about a third of the manager's time
    /// (a big window's thumbnail is millions of pixels drawn). Only the pictures that changed
    /// are drawn again.
    fn refresh_taskview(&mut self) {
        if self.ui.taskview.is_none() {
            return;
        }
        let wanted = self.ui.taskview_wanted(&self.desk);
        let start = pit::ticks();
        let mut made = Vec::new();
        if let Some(tv) = self.ui.taskview.as_mut() {
            tv.thumbs.retain(|(id, t)| wanted.iter().any(|&(w, size)| w == *id && t.as_ref().is_none_or(|t| (t.w, t.h) == size)));
        }
        for &(id, (pw, ph)) in &wanted {
            if self.ui.taskview.as_ref().is_some_and(|tv| tv.thumbs.iter().any(|(i, _)| *i == id)) {
                continue;
            }
            if pit::ticks() >= start + THUMB_BATCH_TICKS {
                break;
            }
            let thumb = self.make_thumb(id, pw, ph);
            if let Some(tv) = self.ui.taskview.as_mut() {
                tv.thumbs.push((id, thumb));
            }
            made.push(id);
        }
        let due = self.ui.taskview.as_ref().is_some_and(|tv| pit::ticks() >= tv.next_refresh);
        if due && made.is_empty() && !wanted.is_empty() {
            let k = self.ui.taskview.as_ref().map_or(0, |tv| tv.rotate) % wanted.len();
            let (id, (pw, ph)) = wanted[k];
            let began = pit::ticks();
            let thumb = self.make_thumb(id, pw, ph);
            let now = pit::ticks();
            if let Some(tv) = self.ui.taskview.as_mut() {
                tv.rotate = k + 1;
                tv.next_refresh = now + (25 / wanted.len() as u64).max(2 * (now - began)).max(1);
                match tv.thumbs.iter_mut().find(|(i, _)| *i == id) {
                    Some(entry) => entry.1 = thumb,
                    None => tv.thumbs.push((id, thumb)),
                }
            }
            made.push(id);
        }
        for id in made {
            let r = self.ui.taskview_picture(&self.desk, id).unwrap_or(self.desk.m.work());
            self.desk.damage(r);
        }
    }

    /// The thumbnails on Alt+Tab's cards (only the big cards have a picture).
    fn make_switcher_thumbs(&mut self) {
        let Some(l) = self.ui.switcher_layout(&self.desk) else { return };
        if !l.big {
            return;
        }
        let (pw, ph) = gfx::ui::switcher::picture_size(gfx::ui::Scale::new(self.desk.m.scale));
        let ids: Vec<u32> = self.ui.switcher.as_ref().map(|(list, _)| list.clone()).unwrap_or_default();
        let mut thumbs = Vec::new();
        for id in ids {
            if let Some(t) = self.make_thumb(id, pw.max(1) as usize, ph.max(1) as usize) {
                thumbs.push((id, t));
            }
        }
        self.ui.set_switcher_thumbs(&mut self.desk, thumbs);
    }

    /// Gives the windows' screens their clients' sizes.
    /// (A window with a pixel layer being resized with the mouse waits: `RESIZE_REST_MS`.)
    fn apply_grids(&mut self) {
        let resting = pit::uptime_ms().saturating_sub(self.resized_at) >= RESIZE_REST_MS;
        let held = match self.capture {
            Some(Capture::Resize { id, .. }) if !resting => self.desk.get(id).map(|w| w.slot),
            _ => None,
        };
        for (slot, cols, rows) in core::mem::take(&mut self.desk.grids) {
            if held == Some(slot) && console::has_surface(slot) {
                self.desk.grids.push((slot, cols, rows));
                continue;
            }
            console::resize_screen(slot, cols.min(MAX_COLS), rows.min(MAX_ROWS));
        }
    }

    fn compose(&mut self) {
        let pointer = mouse::pointer().map(|(x, y)| (x, y, self.shape));
        let fb_gen = self.fb.fb_gen;
        let ok = self.comp.frame(&mut self.desk, &self.ui, &mut ConsoleCells, pointer, &mut |buf, pitch, r| {
            display::blit(fb_gen, buf, pitch, r)
        });
        display::present(fb_gen);
        if !ok {
            // The framebuffer changed under the copy: lay out and draw again next step.
            self.generation = u64::MAX;
        }
    }

    /// For the self-tests: the back buffer's pixel at (x, y).
    #[allow(dead_code)]
    pub fn back_pixel(&self, x: usize, y: usize) -> Option<u32> {
        self.comp.pixel(x, y)
    }
}

/// A mouse event for a program's window, as the event record: the pointer in client pixels.
fn program_event(event: mouse::Event, x: i32, y: i32) -> progwin::Event {
    use mouse::Action;
    let (kind, button, data) = match event.action {
        Action::Move => (progwin::MOVE, 0, 0),
        Action::Down(b) => (progwin::PRESS, b.bit(), 0),
        Action::Up(b) => (progwin::RELEASE, b.bit(), 0),
        Action::Wheel(n) => (progwin::WHEEL, 0, n as i32 as u32),
    };
    let mut e = progwin::Event::new(kind);
    e.button = button;
    e.held = event.buttons;
    e.x = x.clamp(0, i16::MAX as i32) as i16;
    e.y = y.clamp(0, i16::MAX as i32) as i16;
    e.data = data;
    e
}
