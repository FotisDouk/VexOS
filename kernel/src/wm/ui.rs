//! The desktop's look and its own controls: the wallpaper and its icons, the window chrome, the
//! taskbar, the Start menu, the window menu with moving and sizing by keys, snapping by
//! dragging, the Alt+Tab cards and the y/n question. The drawing is `gfx::ui` (the design's
//! measures and colours, host-tested); this file keeps the state, lays the parts out on the
//! desk, and answers the manager's hooks:
//! * `draw_wallpaper`, `draw_window`, `draw_top`: the compositor calls them for each damaged
//!   rectangle through a clipped `Target` (screen pixels). `draw_window` paints every pixel of
//!   the frame's `outer` except `client` (and the compositor paints `inner` less `client`), plus
//!   the shadow, and nothing else.
//! * `hit`, `click`: what the pointer is over in the controls (they lie above the windows; the
//!   icons only where no window is), and what a click there does.
//! * `pointer`: every mouse event, with what the press holds: hover and pressed looks, the
//!   menus following the pointer, icon presses and drags, the snap outline.
//! * `key`, `desktop_key`, `question_key`: keys while a menu, a keyboard move or a question is
//!   open, and while the icons have the keyboard.
//! * `tick`, `windows_changed`: the theme, the clock, the icon grid, the taskbar's scrolling.
//!
//! Everything drawn follows from `Desk` and `Ui` state, and every change damages its rectangle
//! (`wm::selftest::compose` checks for leftovers). Things open through `desktop::launch`.

use super::compose::Target;
use super::context::{self, Act as CtxAct, Kind as CtxKind};
use super::geom::{self, Frame, Metrics, Part, Placement, BOTTOM, RIGHT};
use super::icons::{self, Icons};
use super::wallpaper::{self as picture, Prepared};
use super::runbox::{self, RunBox};
use super::taskview::{self, TaskView, Thumb};
use super::{Command, Desk, Window};
use crate::desktop::home::{Action as IconAction, DESKTOP_DIR};
use crate::desktop::launch::{self, Launch};
use crate::input::{self, Key, Named, MOD_SHIFT};
use crate::mouse::{self, Button as MouseButton};
use crate::shell::CmdError;
use crate::theme;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::ui::window::{self as chrome, Button as ButtonLook, Chrome};
use gfx::ui::taskview as gtv;
use gfx::ui::{bevel, deskicon, dialog, focus_ring, menu, startmenu, switcher, taskbar, toast, wallpaper, Edge, Look, Scale, UiText, Weight};
use gfx::uifont::{UiFont, UI_FONT_DATA};
use gfx::{Canvas, Font, Rect};
use kfs::FileType;

/// What the pointer is over in the desktop's own controls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// The taskbar, between its controls.
    Bar,
    Start,
    /// A window's taskbar button.
    Button(u32),
    /// The taskbar's scroll arrows.
    Back,
    Forward,
    /// The "show desktop" strip at the right end of the taskbar.
    ShowDesktop,
    Clock,
    /// The question's Yes or No button (its close button is No), or the rest of the screen
    /// while it is asked.
    Yes,
    No,
    Question,
    /// A card of the Alt+Tab switcher.
    Switcher(usize),
    /// A row of the Start menu, of its Programs list, of the window menu.
    StartRow(usize),
    Flyout(usize),
    MenuRow(usize),
    /// A menu or panel, away from anything that can be picked.
    Menu,
    /// Anywhere else while a menu or a keyboard move is open: a click there closes it.
    Away,
    /// A desktop icon.
    Icon(usize),
    /// A row of a context menu.
    CtxRow(usize),
    /// The Task View button on the taskbar.
    TaskView,
    /// The background jobs item of the tray: it opens the Task Manager.
    Jobs,
    /// A toast (the first is the lowest): a click removes it.
    Toast(usize),
    /// In the Task View: a desktop's tile (the New tile is number `desktops`), a window's card,
    /// a card's close button, the strip's arrows, and the dimmed rest.
    TvTile(usize),
    TvCard(usize),
    TvClose(usize),
    TvBack,
    TvForward,
    TvAway,
}

/// What a click on the desktop's controls asks the manager to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    None,
    Command(Command),
    /// A taskbar button: focus the window, bring it back, or minimise it if it has the
    /// keyboard.
    Taskbar(u32),
    /// Close this window (a middle click on its taskbar button, the window menu's Close).
    Close(u32),
    /// The answer to the question.
    Answer(bool),
}

/// What a mouse press holds (the manager's capture, as far as the look needs it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Held {
    /// A part of a window: a title-bar button, the client, an edge.
    Window(u32, Part),
    /// Dragging a title bar: the window's own rectangle when the drag started.
    Move { id: u32, start: Rect },
    Ui(Hit),
    Other,
}

/// What the pointer is over, for hover and pressed looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Over {
    Window(u32, Part),
    Ui(Hit),
}

/// A y/n question in a dialog in the middle of the work area.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Question {
    pub text: String,
    /// The focus is on Yes (it starts on No: every question here destroys something).
    pub yes: bool,
}

/// The questions the look asks itself (the manager asks about leaving).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Restart,
    ShutDown,
}

/// The open Start menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Start {
    pub focused: Option<usize>,
    /// The Programs list is open, and its focused row.
    pub flyout: Option<Option<usize>>,
    /// Scroll positions of the menu and the list.
    first: usize,
    flyout_first: usize,
}

/// The open window menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WinMenu {
    pub id: u32,
    pub rect: Rect,
    pub focused: Option<usize>,
}

/// What a context menu is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CtxTarget {
    /// A desktop icon.
    Icon(usize),
    Wallpaper,
    /// An entry of the Files window of this task slot (its picks go to it as keys).
    Files(usize),
    /// "Move to desktop" for this window.
    MoveWindow(u32),
}

/// A short message in a box (the desktop-switch label, section 8 of the design): the desktop's
/// name after a switch, or why something did not happen. Shown for 1.5 s (`until`, in ticks), or
/// until it is taken away (`u64::MAX`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Label {
    pub text: String,
    pub until: u64,
}

/// How long the desktop-switch label shows (ticks).
const LABEL_TICKS: u64 = 150;

/// The open context menu.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ctx {
    pub target: CtxTarget,
    pub rows: Vec<context::Row>,
    pub rect: Rect,
    pub focused: Option<usize>,
}

/// The Run box's parts, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunLayout {
    pub outer: Rect,
    pub client: Rect,
    pub label: Rect,
    pub field: Rect,
    pub message: Rect,
    pub ok: Rect,
    pub cancel: Rect,
    pub close: Rect,
}

/// Moving (or sizing) a window by keys: the ring shows where it goes, Enter puts it there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyMove {
    pub id: u32,
    pub size: bool,
    start: Rect,
    dx: i32,
    dy: i32,
    pub rect: Rect,
}

/// The Start menu's rows that do something (indices into `startmenu::M1_ROWS`).
pub const TERMINAL: usize = 0;
pub const FILES: usize = 1;
pub const EDITOR: usize = 2;
pub const PAINT: usize = 3;
pub const DEMO_3D: usize = 4;
pub const TASK_MANAGER: usize = 5;
pub const PROGRAMS: usize = 7;
pub const DOCUMENTS: usize = 8;
pub const PICTURES: usize = 9;
pub const MANUAL: usize = 10;
pub const LEAVE: usize = 12;
pub const RESTART: usize = 13;
pub const SHUT_DOWN: usize = 14;

/// The Programs list's width and its most rows before it scrolls (u).
const FLYOUT_W: i32 = 280;
const FLYOUT_ROWS: i32 = 12;

/// The window menu's rows.
const RESTORE: usize = 0;
const MOVE: usize = 1;
const SIZE: usize = 2;
const MINIMISE: usize = 3;
const MAXIMISE: usize = 4;
const MOVE_TO: usize = 6;
const CLOSE: usize = 8;

/// What a window's title shows while it is moved or sized by keys.
pub const MOVING: &str = "Move: arrows, Enter ok, Esc cancel";
pub const SIZING: &str = "Size: arrows, Enter ok, Esc cancel";

/// How long a toast shows (ticks): about 3 s.
const TOAST_TICKS: u64 = 300;

/// A toast about a background job that ended (design section 8).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ToastItem {
    pub title: String,
    pub text: String,
    pub error: bool,
    /// The tick after which it goes.
    pub until: u64,
}

/// The title of the desktop's own questions.
const OWNER: &[u8] = b"VexOS";

pub struct Ui {
    look: Look,
    /// `display::generation` the look was made for.
    generation: u64,
    /// The picture at screen size, if `theme wallpaper` names one that could be read; what it
    /// was made from (also when that failed, so it is not tried again every step).
    wall: Option<Prepared>,
    wall_key: Option<picture::Key>,
    /// The eye wallpaper, while `theme wallpaper eye` is set.
    eye: Option<super::eyelayer::EyeLayer>,
    font: Option<UiFont<'static>>,
    /// The clock's lines (time, then date) as last drawn.
    clock: Vec<String>,
    pub question: Option<Question>,
    asked: Option<Asked>,
    /// While Alt+Tab is held: the list (window ids, most recent first) and the chosen entry.
    pub switcher: Option<(Vec<u32>, usize)>,
    pub start: Option<Start>,
    /// The Programs list: (name shown, path).
    pub programs: Vec<(String, String)>,
    pub menu: Option<WinMenu>,
    pub ctx: Option<Ctx>,
    /// The Run box, and the lines it ran (kept while the desktop runs).
    pub run: Option<RunBox>,
    pub run_history: Vec<String>,
    pub keymove: Option<KeyMove>,
    /// The Task View, while it is open, and the wallpaper at a tile's size for its strip.
    pub taskview: Option<TaskView>,
    tv_wall: Option<Thumb>,
    /// The desktop-switch label, or a message in the same box.
    pub label: Option<Label>,
    /// Background jobs running, as the tray last showed them, and the toasts on show (the
    /// oldest first: the first is the lowest).
    pub jobs: usize,
    pub toasts: Vec<ToastItem>,
    /// Alt+D: the window to send, until a desktop number comes.
    pub send: Option<u32>,
    /// The thumbnails on Alt+Tab's cards (by window id), made when it opens.
    pub switcher_thumbs: Vec<(u32, Thumb)>,
    /// Where the left button went down last (a drag in the Task View starts a few pixels away).
    press: (i32, i32),
    /// A title bar is dragged to an edge: where the window would go.
    pub snap: Option<(Placement, Rect)>,
    hover: Option<Over>,
    pressed: Option<Over>,
    /// Where the pointer was last.
    pointer: (i32, i32),
    pub icons: Icons,
    /// The first taskbar button shown when they scroll.
    bar_first: usize,
    /// The focused window and the number of windows when the taskbar last scrolled to the
    /// focused button: it scrolls there again only when one of them changes, so the arrows work.
    bar_seen: (Option<u32>, usize),
    /// Made by [`Ui::fixed`]: the default theme, whatever the user saved.
    fixed: bool,
}

/// `a` with `b`, either of which may be empty.
fn join(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        b
    } else if b.is_empty() {
        a
    } else {
        a.union(&b)
    }
}

/// A rectangle and its 4 u shadow.
fn with_shadow(r: Rect, m: &Metrics) -> Rect {
    if r.is_empty() {
        r
    } else {
        r.union(&r.translate(m.shadow, m.shadow))
    }
}

/// `r` grown by `d` on every side (shrunk for a negative `d`).
fn grow(r: Rect, d: i32) -> Rect {
    Rect::new(r.x - d, r.y - d, (r.w + 2 * d).max(0), (r.h + 2 * d).max(0))
}

fn scale(desk: &Desk) -> Scale {
    Scale::new(desk.m.scale)
}

/// The icon of a window, from its title.
pub fn window_icon(win: &Window) -> gfx::ui::Icon {
    use gfx::ui::Icon as A;
    let t = win.title.as_str();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("terminal") || lower == "shell" {
        return A::TERMINAL;
    }
    if lower == "task manager" {
        return A::TASKS;
    }
    if lower.starts_with("paint") || lower.ends_with("- paint") {
        return A::PAINT;
    }
    if lower.ends_with("- files") || lower.starts_with("files") {
        return A::FILES;
    }
    if lower.contains("hex editor") {
        return A::HEX;
    }
    if lower.contains("text editor") || lower.starts_with(&crate::editor::UNTITLED.to_ascii_lowercase()) {
        return A::EDITOR;
    }
    let name = t.split(" - ").next().unwrap_or(t).trim_end_matches(" *");
    match FileType::from_name(name) {
        FileType::Text if name.contains('.') => A::EDITOR,
        FileType::Image => A::IMAGE_VIEWER,
        FileType::Model => A::MODEL_VIEWER,
        FileType::Raw | FileType::Kernel | FileType::Boot => A::HEX,
        t @ (FileType::Exe | FileType::Asm | FileType::Script) => icons::file_art(t),
        _ => A::TERMINAL,
    }
}

impl Ui {
    pub fn new() -> Ui {
        Ui::make(false)
    }

    /// A desktop's look that ignores what the user saved, for the self-tests that run at every
    /// boot: the default theme's colours and clock, no wallpaper picture, and only the built-in
    /// icons in their usual places (not `/desktop` or `icons.cfg`).
    pub fn fixed() -> Ui {
        Ui::make(true)
    }

    fn make(fixed: bool) -> Ui {
        let mut ui = Ui::with_theme(if fixed { theme::Theme::DEFAULT } else { theme::current() });
        ui.fixed = fixed;
        if fixed {
            ui.icons.set(crate::desktop::home::icons_for(DESKTOP_DIR, Vec::new()), Vec::new());
        } else {
            ui.icons.load();
            // jobs that ended before this desktop started get no toast
            drop(crate::task::take_job_toasts());
        }
        ui.jobs = crate::task::running_jobs();
        ui
    }

    fn with_theme(theme: theme::Theme) -> Ui {
        let icons = Icons::new();
        Ui {
            look: theme.look(),
            generation: crate::display::generation(),
            wall: None,
            wall_key: None,
            font: UiFont::parse(UI_FONT_DATA),
            clock: Vec::new(),
            question: None,
            asked: None,
            switcher: None,
            start: None,
            programs: Vec::new(),
            menu: None,
            ctx: None,
            run: None,
            run_history: Vec::new(),
            keymove: None,
            taskview: None,
            tv_wall: None,
            label: None,
            jobs: 0,
            toasts: Vec::new(),
            send: None,
            switcher_thumbs: Vec::new(),
            press: (0, 0),
            snap: None,
            hover: None,
            pressed: None,
            pointer: (-1, -1),
            icons,
            bar_first: 0,
            bar_seen: (None, 0),
            fixed: false,
            eye: None,
        }
    }

    /// The theme this desktop draws with: the user's, or the default one for [`Ui::fixed`].
    fn theme(&self) -> theme::Theme {
        if self.fixed {
            theme::Theme::DEFAULT
        } else {
            theme::current()
        }
    }

    /// The chrome's text at a scale (`bios`: the 8x16 font, for missing characters and
    /// fallback 2; widths do not need it).
    fn text<'a>(&'a self, s: Scale, bios: Option<Font<'a>>) -> UiText<'a> {
        UiText::new(self.font.as_ref(), bios, s)
    }

    /// Something of the desktop's own has the keyboard: every key goes to the manager.
    pub fn modal(&self) -> bool {
        self.question.is_some() || self.switcher.is_some() || self.start.is_some() || self.menu.is_some() || self.ctx.is_some() || self.run.is_some() || self.keymove.is_some() || self.taskview.is_some() || self.send.is_some()
    }

    fn set_modal(&self) {
        super::set_modal(self.modal());
    }

    // --- Layout ---

    /// The taskbar.
    pub fn bar(m: &Metrics) -> Rect {
        let s = m.screen;
        Rect::new(s.x, s.y + s.h - m.taskbar, s.w, m.taskbar)
    }

    /// The taskbar buttons: the windows of the current desktop, in the order they were opened.
    fn bar_ids(desk: &Desk) -> Vec<u32> {
        desk.ids_on(desk.current)
    }

    fn clock_lines(&self) -> Vec<&[u8]> {
        self.clock.iter().map(|l| l.as_bytes()).collect()
    }

    /// The taskbar's layout over `screen` (the desk's, or moved for drawing).
    pub fn bar_layout(&self, desk: &Desk, screen: Rect, count: usize) -> taskbar::Layout {
        let s = scale(desk);
        let text = self.text(s, None);
        let clock_w = taskbar::clock_width(&text, s, &self.clock_lines());
        taskbar::Layout::with_tray(screen, s, count, self.bar_first, true, clock_w, taskbar::jobs_width(&text, s))
    }

    pub fn start_rect(&self, desk: &Desk) -> Rect {
        startmenu::rect(desk.m.work(), scale(desk), &startmenu::M1_ROWS)
    }

    fn flyout_rows(programs: &[(String, String)]) -> Vec<startmenu::Row<'_>> {
        use startmenu::{Lead, Row};
        if programs.is_empty() {
            return alloc::vec![Row::Item { lead: Lead::None, label: b"(no programs)", flyout: false, disabled: true }];
        }
        programs
            .iter()
            .map(|(name, path)| Row::Item { lead: Lead::Icon(icons::file_art(FileType::from_name(path))), label: name.as_bytes(), flyout: false, disabled: false })
            .collect()
    }

    /// The Programs list: right of the menu, its top level with the Programs row, moved up to
    /// stay on the screen, at most 12 rows tall (then it scrolls).
    pub fn flyout_rect(&self, desk: &Desk, start: &Start) -> Rect {
        let s = scale(desk);
        let menu = self.start_rect(desk);
        let rows = Self::flyout_rows(&self.programs);
        let work = desk.m.work();
        let h = (s.px(startmenu::full_height(&rows)) as i64)
            .min(s.px(8 + startmenu::ROW * FLYOUT_ROWS) as i64)
            .min(work.h as i64);
        // the Programs row's top: the rows above it from the first shown, under the frame
        let above: i32 = startmenu::M1_ROWS[start.first.min(PROGRAMS)..PROGRAMS]
            .iter()
            .map(|r| if matches!(r, startmenu::Row::Separator) { startmenu::SEPARATOR } else { startmenu::ROW })
            .sum();
        let arrow = if start.first > 0 { 16 } else { 0 };
        let row_top = menu.y as i64 + s.px(above + arrow) as i64;
        let y = row_top.min(work.bottom() - h).max(work.y as i64);
        Rect::new(menu.x + menu.w, y as i32, s.px(FLYOUT_W), h as i32)
    }

    fn menu_entries(win: &Window) -> [menu::Entry<'static>; 9] {
        use menu::Entry::{Item, Separator};
        let normal = win.place == Placement::Normal;
        [
            Item { label: b"Restore", key: b'r', hint: b"Alt+X", disabled: normal },
            Item { label: b"Move", key: b'm', hint: b"", disabled: !normal },
            Item { label: b"Size", key: b's', hint: b"", disabled: !normal },
            Item { label: b"Minimise", key: b'n', hint: b"Alt+M", disabled: false },
            Item { label: b"Maximise", key: b'x', hint: b"Alt+X", disabled: !normal },
            Separator,
            Item { label: b"Move to desktop", key: b'd', hint: b"Alt+D", disabled: false },
            Separator,
            Item { label: b"Close", key: b'c', hint: b"Alt+Q", disabled: false },
        ]
    }

    pub fn dialog(&self, desk: &Desk) -> dialog::Layout {
        let s = scale(desk);
        dialog::Layout::new(desk.m.work(), s, &self.text(s, None))
    }

    /// The Run box: 400 x 136 u, centred in the work area.
    pub fn run_layout(&self, desk: &Desk) -> RunLayout {
        use gfx::ui::window::{self as w, Frame};
        let s = scale(desk);
        let work = desk.m.work();
        let (width, height) = (s.px(400), s.px(136));
        let outer = Rect::new(work.x + (work.w - width) / 2, work.y + (work.h - height) / 2, width, height);
        let p = w::parts(outer, s, Frame::Normal);
        let c = p.client;
        let (bw, bh) = (s.px(80), s.px(28));
        let cancel = Rect::new(c.right() as i32 - s.px(16) - bw, c.y + s.px(72), bw, bh);
        let ok = Rect::new(cancel.x - s.px(8) - bw, cancel.y, bw, bh);
        RunLayout {
            outer,
            client: c,
            label: Rect::new(c.x + s.px(16), c.y + s.px(8), c.w - s.px(32), s.px(16)),
            field: Rect::new(c.x + s.px(16), c.y + s.px(28), c.w - s.px(32), s.px(24)),
            message: Rect::new(c.x + s.px(16), c.y + s.px(54), c.w - s.px(32), s.px(16)),
            ok,
            cancel,
            close: p.close,
        }
    }

    pub fn switcher_layout(&self, desk: &Desk) -> Option<switcher::Layout> {
        let (list, at) = self.switcher.as_ref()?;
        Some(switcher::Layout::new(desk.m.work(), scale(desk), list.len(), *at))
    }

    fn switcher_bounds(&self, desk: &Desk) -> Rect {
        self.switcher_layout(desk).map_or(Rect::EMPTY, |l| l.bounds())
    }

    fn start_bounds(&self, desk: &Desk) -> Rect {
        let Some(st) = &self.start else { return Rect::EMPTY };
        let mut r = with_shadow(self.start_rect(desk), &desk.m);
        if st.flyout.is_some() {
            r = join(r, with_shadow(self.flyout_rect(desk, st), &desk.m));
        }
        r
    }

    /// The grid cell of icon `i` on the screen.
    pub fn icon_cell(&self, desk: &Desk, i: usize) -> Option<Rect> {
        let &(c, r) = self.icons.pos.get(i)?;
        Some(deskicon::cell(desk.m.work(), scale(desk), c, r))
    }

    /// The icon under (`x`, `y`): its box (the cell less 8 u on every side).
    fn icon_at(&self, desk: &Desk, x: i32, y: i32) -> Option<usize> {
        let (c, r) = deskicon::cell_at(desk.m.work(), scale(desk), x, y)?;
        let i = self.icons.at(c, r)?;
        grow(self.icon_cell(desk, i)?, -desk.m.px(8)).contains(x, y).then_some(i)
    }

    // --- Drawing ---

    pub fn draw_wallpaper(&self, t: &mut Target, desk: &Desk) {
        let p = t.p;
        let bios = Font::new(8, 16, &p.font[..]);
        let s = scale(desk);
        let work = desk.m.work();
        let Some((mut c, ox, oy)) = t.canvas() else { return };
        let look = &self.look;
        let screen = desk.m.screen;
        wallpaper::draw(&mut c, look, screen.translate(-ox, -oy));
        if let Some(p) = &self.wall {
            if let Some(view) = gfx::View::new(&p.pixels, p.width, p.height, p.width) {
                let (cw, ch) = (c.width() as i32, c.height() as i32);
                c.blit(&view, Rect::new(ox - screen.x, oy - screen.y, cw, ch), 0, 0);
            }
        }
        // the eye (text art) goes over the black and under the icons
        let (mut c, ox, oy) = match &self.eye {
            Some(eye) => {
                drop(c);
                eye.draw(t, wallpaper::background(look));
                let Some(again) = t.canvas() else { return };
                again
            }
            None => (c, ox, oy),
        };
        let text = self.text(s, bios);
        let clip = Rect::new(ox, oy, c.width() as i32, c.height() as i32);
        let focused = desk.focused.is_none();
        let drag = self.icons.drag.filter(|d| d.picked);
        for (i, icon) in self.icons.list.iter().enumerate() {
            let Some(cell) = self.icon_cell(desk, i) else { continue };
            if cell.overlaps(&clip) {
                let lifted = drag.is_some_and(|d| d.icon == i);
                let st = deskicon::State { selected: i == self.icons.selected && !lifted, focused, lifted };
                deskicon::draw(&mut c, look, &text, s, cell.translate(-ox, -oy), icons::art(icon), icon.name.as_bytes(), st);
            }
        }
        // a dragged icon, in full colour in the cell under the pointer
        if let Some(d) = drag {
            if let (Some((col, row)), Some(icon)) = (d.to, self.icons.list.get(d.icon)) {
                let cell = deskicon::cell(work, s, col, row);
                if cell.overlaps(&clip) {
                    let st = deskicon::State { selected: true, focused, lifted: false };
                    deskicon::draw(&mut c, look, &text, s, cell.translate(-ox, -oy), icons::art(icon), icon.name.as_bytes(), st);
                }
            }
        }
    }

    pub fn draw_window(&self, t: &mut Target, desk: &Desk, win: &Window, f: &Frame) {
        if f.title.is_empty() {
            return; // full screen: the client is all of it
        }
        let p = t.p;
        let bios = Font::new(8, 16, &p.font[..]);
        let s = scale(desk);
        let Some((mut c, ox, oy)) = t.canvas() else { return };
        let look = &self.look;
        let outer = f.outer.translate(-ox, -oy);
        if f.normal {
            gfx::ui::shadow(&mut c, look, s, outer);
        }
        let frame = match win.place {
            Placement::Normal => chrome::Frame::Normal,
            Placement::Left => chrome::Frame::SnappedLeft,
            Placement::Right => chrome::Frame::SnappedRight,
            _ => chrome::Frame::Maximised,
        };
        let title: &str = match self.keymove {
            Some(k) if k.id == win.id && k.size => SIZING,
            Some(k) if k.id == win.id => MOVING,
            _ => &win.title,
        };
        let state = |part: Part| {
            if self.pressed == Some(Over::Window(win.id, part)) {
                ButtonLook::Pressed
            } else if self.hover == Some(Over::Window(win.id, part)) && self.pressed.is_none() {
                ButtonLook::Hover
            } else {
                ButtonLook::Normal
            }
        };
        let look_of = Chrome {
            title: title.as_bytes(),
            icon: window_icon(win),
            active: desk.focused == Some(win.id),
            frame,
            buttons: [state(Part::Minimise), state(Part::Maximise), state(Part::Close)],
            ring: false,
            close_only: false,
        };
        chrome::draw(&mut c, look, &self.text(s, bios), s, outer, &look_of);
        // the core's line of a snapped window (where gfx draws it too, so they always agree)
        c.fill_rect(f.line.translate(-ox, -oy), look.window_border);
    }

    pub fn draw_top(&self, t: &mut Target, desk: &Desk) {
        let p = t.p;
        let bios = Font::new(8, 16, &p.font[..]);
        let s = scale(desk);
        let m = &desk.m;
        let Some((mut canvas, ox, oy)) = t.canvas() else { return };
        let c = &mut canvas;
        let look = &self.look;
        let text = self.text(s, bios);
        let mv = |r: Rect| r.translate(-ox, -oy);

        if !desk.full_screen_on_top() {
            self.draw_bar(c, desk, &text, ox, oy);
        }
        if let Some((_, r)) = self.snap {
            chrome::snap_preview(c, look, s, mv(r));
        }
        if let Some(k) = self.keymove {
            gfx::ui::focus_ring(c, look, s, mv(k.rect));
        }
        if let Some(wm) = &self.menu {
            if let Some(win) = desk.get(wm.id) {
                menu::draw(c, look, &text, s, mv(wm.rect), &Self::menu_entries(win), wm.focused);
            }
        }
        if let Some(cm) = &self.ctx {
            menu::draw(c, look, &text, s, mv(cm.rect), &context::entries(&cm.rows), cm.focused);
        }
        if let Some(run) = &self.run {
            self.draw_run(c, desk, &text, run, ox, oy);
        }
        if let Some(st) = &self.start {
            startmenu::draw(c, look, &text, s, mv(self.start_rect(desk)), &startmenu::M1_ROWS, st.first, st.focused);
            if let Some(focused) = st.flyout {
                let rows = Self::flyout_rows(&self.programs);
                startmenu::draw(c, look, &text, s, mv(self.flyout_rect(desk, st)), &rows, st.flyout_first, focused);
            }
        }
        if let Some((list, at)) = &self.switcher {
            let l = switcher::Layout::new(mv(m.work()), s, list.len(), *at);
            let pic = switcher::picture_size(s);
            let cards: Vec<switcher::Card> = list
                .iter()
                .filter_map(|&id| desk.get(id))
                .map(|w| {
                    let thumb = self.switcher_thumbs.iter().find(|(id, _)| *id == w.id).map(|(_, t)| t);
                    let pic = thumb.filter(|t| (t.w, t.h) == (pic.0 as usize, pic.1 as usize)).and_then(|t| gfx::View::new(&t.px, t.w, t.h, t.w));
                    switcher::Card { title: w.title.as_bytes(), icon: window_icon(w), minimised: w.minimised, pic }
                })
                .collect();
            switcher::draw(c, look, &text, s, &l, &cards, *at);
        }
        if let Some(tv) = &self.taskview {
            self.draw_taskview(c, desk, tv, &text, ox, oy);
        }
        if let Some(label) = &self.label {
            let r = self.label_rect(desk, label);
            gfx::ui::shadow(c, look, s, mv(r));
            c.fill_rect(mv(r), look.switcher.bg);
            c.rect_outline(mv(r), s.px(1), look.window_border);
            text.draw_centered(c, Weight::Regular, mv(r), label.text.as_bytes(), look.switcher.fg);
        }
        if !self.toasts.is_empty() && !desk.full_screen_on_top() {
            let work = mv(m.work());
            let icon = icons::file_art(FileType::Exe);
            for (i, t) in self.toasts.iter().enumerate() {
                let toast = toast::Toast { title: t.title.as_bytes(), text: t.text.as_bytes(), icon, error: t.error };
                toast::draw(c, look, &text, s, toast::rect(work, s, i), &toast);
            }
        }
        if let Some(q) = &self.question {
            gfx::ui::darken_rect(c, look, mv(m.screen), 112);
            let d = self.dialog(desk);
            let d = dialog::Layout { outer: mv(d.outer), client: mv(d.client), yes: mv(d.yes), no: mv(d.no), close: mv(d.close) };
            dialog::draw(c, look, &text, s, &d, OWNER, q.text.as_bytes(), q.yes, ButtonLook::Normal);
        }
    }

    /// The Task View: the strip's tiles (each desktop in miniature), the chosen desktop's cards.
    fn draw_taskview(&self, c: &mut Canvas, desk: &Desk, tv: &TaskView, text: &UiText, ox: i32, oy: i32) {
        let (look, s, m) = (&self.look, scale(desk), &desk.m);
        let l = gtv::Layout::new(m.work().translate(-ox, -oy), s, Self::tv_params(desk, tv));
        let n = desk.desktops;
        let names: Vec<String> = (0..n).map(super::desktop_name).collect();
        let shorts: Vec<String> = (1..=n).map(|i| format!("{i}")).collect();
        let miniatures: Vec<Vec<gtv::TileWin>> = (0..n)
            .map(|d| {
                desk.windows
                    .iter()
                    .filter(|w| w.desktop == d && w.visible())
                    .map(|w| {
                        let f = w.frame(m);
                        gtv::TileWin { rect: f.outer, active: d == desk.current && desk.focused == Some(w.id), bar: f.title.h }
                    })
                    .collect()
            })
            .collect();
        let wall = self.tv_wall.as_ref().and_then(|t| gfx::View::new(&t.px, t.w, t.h, t.w));
        let tiles: Vec<gtv::TileView> = (0..n)
            .map(|d| gtv::TileView {
                label: names[d].as_bytes(),
                short: shorts[d].as_bytes(),
                current: d == desk.current,
                viewed: d == tv.desk,
                focused: !tv.grid && tv.tile == d,
                drop: tv.drop == Some(d),
                count: desk.windows.iter().filter(|w| w.desktop == d).count(),
                wall,
                windows: &miniatures[d],
            })
            .collect();
        let pic = l.picture_size();
        let cards: Vec<gtv::CardView> = desk
            .ids_on(tv.desk)
            .iter()
            .enumerate()
            .filter_map(|(i, &id)| {
                let w = desk.get(id)?;
                let thumb = tv.thumb(id).filter(|t| (t.w, t.h) == (pic.0 as usize, pic.1 as usize));
                Some(gtv::CardView {
                    title: w.title.as_bytes(),
                    icon: window_icon(w),
                    minimised: w.minimised,
                    pic: thumb.and_then(|t| gfx::View::new(&t.px, t.w, t.h, t.w)),
                    selected: tv.grid && tv.card == i,
                    close: tv.close_shown(i),
                    close_hover: tv.over == Some(taskview::Over::Close(i)),
                    lifted: tv.drag == Some(id),
                })
            })
            .collect();
        let content = gtv::Content {
            screen: (m.screen.w, m.screen.h),
            tiles: &tiles,
            new_focused: !tv.grid && tv.tile == n,
            new_drop: tv.drop == Some(n),
            cards: &cards,
        };
        gtv::draw(c, look, text, s, &l, &content);
    }

    fn draw_run(&self, c: &mut Canvas, desk: &Desk, text: &UiText, run: &RunBox, ox: i32, oy: i32) {
        use gfx::ui::window::{self as w, Frame};
        let (look, s) = (&self.look, scale(desk));
        let l = self.run_layout(desk);
        let mv = |r: Rect| r.translate(-ox, -oy);
        gfx::ui::shadow(c, look, s, mv(l.outer));
        let chrome = Chrome {
            title: b"Run",
            icon: gfx::ui::Icon::TERMINAL,
            active: true,
            frame: Frame::Normal,
            buttons: [ButtonLook::Normal, ButtonLook::Normal, ButtonLook::Normal],
            ring: false,
            close_only: true,
        };
        w::draw(c, look, text, s, mv(l.outer), &chrome);
        c.fill_rect(mv(l.client), look.window.bg);
        text.draw_fit(c, Weight::Regular, l.label.x - ox, l.label.y - oy, l.label.w, b"Type a program or file name:", look.window.fg);
        let field = mv(l.field);
        let inner = bevel(c, look, s, field, look.content.bg, Some(look.window_border), Edge::Sunken);
        // the end of the line shows when it is longer than the field
        let room = (inner.w - s.px(12)).max(0);
        let line = run.text.as_bytes();
        let start = (0..=line.len()).find(|&i| text.width(Weight::Regular, &line[i..]) <= room).unwrap_or(line.len());
        let x = inner.x + s.px(6);
        let top = inner.y + (inner.h - text.line()) / 2;
        let w_text = text.draw(c, Weight::Regular, x, top, &line[start..], look.content.fg);
        if run.focus == runbox::Focus::Field {
            c.fill_rect(Rect::new(x + w_text, top, s.px(1).max(1), text.line()), look.content.fg);
        }
        if !run.message.is_empty() {
            text.draw_fit(c, Weight::Regular, l.message.x - ox, l.message.y - oy, l.message.w, run.message.as_bytes(), look.window.fg);
        }
        for (r, label, bold, which) in [(l.ok, &b"OK"[..], true, runbox::Focus::Ok), (l.cancel, &b"Cancel"[..], false, runbox::Focus::Cancel)] {
            let r = mv(r);
            bevel(c, look, s, r, look.window.bg, Some(look.window_border), Edge::Raised);
            text.draw_centered(c, if bold { Weight::Bold } else { Weight::Regular }, r, label, look.window.fg);
            if run.focus == which {
                focus_ring(c, look, s, r);
            }
        }
    }

    fn draw_bar(&self, c: &mut Canvas, desk: &Desk, text: &UiText, ox: i32, oy: i32) {
        let s = scale(desk);
        let entries: Vec<taskbar::Entry> = Self::bar_ids(desk)
            .iter()
            .filter_map(|&id| desk.get(id))
            .map(|w| {
                let me = Over::Ui(Hit::Button(w.id));
                taskbar::Entry {
                    title: w.title.as_bytes(),
                    icon: window_icon(w),
                    state: if w.minimised {
                        taskbar::State::Minimised
                    } else if desk.focused == Some(w.id) {
                        taskbar::State::Active
                    } else {
                        taskbar::State::Normal
                    },
                    hover: self.hover == Some(me),
                    pressed: self.pressed == Some(me),
                }
            })
            .collect();
        let clock = self.clock_lines();
        let bar = taskbar::Bar {
            entries: &entries,
            start_open: self.start.is_some() || self.pressed == Some(Over::Ui(Hit::Start)),
            start_hover: self.hover == Some(Over::Ui(Hit::Start)),
            start_focus: false,
            clock: &clock,
            jobs: Some(self.jobs),
        };
        let l = self.bar_layout(desk, desk.m.screen.translate(-ox, -oy), entries.len());
        taskbar::draw(c, &self.look, text, s, &l, &bar);
    }

    // --- Hit tests and clicks ---

    /// The desktop's control at (`x`, `y`), if any: they lie above every window.
    pub fn hit(&self, desk: &Desk, x: i32, y: i32) -> Option<Hit> {
        let m = &desk.m;
        let s = scale(desk);
        if self.question.is_some() {
            let d = self.dialog(desk);
            return Some(if d.yes.contains(x, y) {
                Hit::Yes
            } else if d.no.contains(x, y) || d.close.contains(x, y) {
                Hit::No
            } else {
                Hit::Question
            });
        }
        if let Some(l) = self.switcher_layout(desk) {
            if let Some(i) = l.card_at(x, y) {
                return Some(Hit::Switcher(i));
            }
            if l.panel.contains(x, y) {
                return Some(Hit::Menu);
            }
        }
        if self.run.is_some() {
            let l = self.run_layout(desk);
            return Some(if l.ok.contains(x, y) {
                Hit::Yes
            } else if l.cancel.contains(x, y) || l.close.contains(x, y) {
                Hit::No
            } else if l.outer.contains(x, y) {
                Hit::Menu
            } else {
                Hit::Away
            });
        }
        if let Some(cm) = &self.ctx {
            if cm.rect.contains(x, y) {
                return Some(menu::row_at(cm.rect, s, &context::entries(&cm.rows), x, y).map_or(Hit::Menu, Hit::CtxRow));
            }
            return Some(Hit::Away);
        }
        if let Some(wm) = &self.menu {
            if let Some(win) = desk.get(wm.id) {
                if wm.rect.contains(x, y) {
                    return Some(menu::row_at(wm.rect, s, &Self::menu_entries(win), x, y).map_or(Hit::Menu, Hit::MenuRow));
                }
                return Some(Hit::Away);
            }
        }
        if let Some(st) = &self.start {
            let r = self.start_rect(desk);
            if r.contains(x, y) {
                return Some(startmenu::row_at(r, s, &startmenu::M1_ROWS, st.first, x, y).map_or(Hit::Menu, Hit::StartRow));
            }
            if st.flyout.is_some() {
                let f = self.flyout_rect(desk, st);
                if f.contains(x, y) {
                    let rows = Self::flyout_rows(&self.programs);
                    return Some(startmenu::row_at(f, s, &rows, st.flyout_first, x, y).map_or(Hit::Menu, Hit::Flyout));
                }
            }
            if self.bar_layout(desk, m.screen, 0).start.contains(x, y) {
                return Some(Hit::Start);
            }
            return Some(Hit::Away);
        }
        if self.keymove.is_some() {
            return Some(Hit::Away);
        }
        if let Some(tv) = &self.taskview {
            if m.work().contains(x, y) {
                return Some(self.tv_hit(desk, tv, x, y));
            }
        }
        if !desk.full_screen_on_top() {
            if let Some(i) = toast::at_point(m.work(), s, self.toasts.len(), x, y) {
                return Some(Hit::Toast(i));
            }
        }
        if !desk.full_screen_on_top() && Self::bar(m).contains(x, y) {
            let ids = Self::bar_ids(desk);
            let l = self.bar_layout(desk, m.screen, ids.len());
            let hit = if l.start.contains(x, y) {
                Hit::Start
            } else if l.task_view.is_some_and(|r| r.contains(x, y)) {
                Hit::TaskView
            } else if l.sliver.contains(x, y) {
                Hit::ShowDesktop
            } else if l.jobs.contains(x, y) {
                Hit::Jobs
            } else if l.well.contains(x, y) {
                Hit::Clock
            } else if l.back.is_some_and(|r| r.contains(x, y)) {
                Hit::Back
            } else if l.forward.is_some_and(|r| r.contains(x, y)) {
                Hit::Forward
            } else {
                (0..ids.len()).find(|&i| l.button(i).is_some_and(|r| r.contains(x, y))).map_or(Hit::Bar, |i| Hit::Button(ids[i]))
            };
            return Some(hit);
        }
        if !desk.full_screen_on_top() && desk.hit(x, y).is_none() {
            return self.icon_at(desk, x, y).map(Hit::Icon);
        }
        None
    }

    /// A mouse button `button` was let go on `hit`, where it was also pressed.
    pub fn click(&mut self, desk: &mut Desk, hit: Hit, button: MouseButton) -> Action {
        use MouseButton::*;
        // the taskbar stays under the Task View: using it ends the view
        if self.taskview.is_some() && !matches!(hit, Hit::TvTile(_) | Hit::TvCard(_) | Hit::TvClose(_) | Hit::TvBack | Hit::TvForward | Hit::TvAway | Hit::TaskView) {
            self.close_taskview(desk);
        }
        match (hit, button) {
            (Hit::Start, Left) => {
                self.toggle_start(desk, false);
                Action::None
            }
            (Hit::ShowDesktop, Left) => Action::Command(Command::ShowDesktop),
            (Hit::Button(id), Left) => Action::Taskbar(id),
            (Hit::Button(id), Middle) => Action::Close(id),
            (Hit::TaskView, Left) => Action::Command(Command::TaskView),
            (Hit::Jobs, Left) => Action::Command(Command::TaskManager),
            (Hit::Toast(i), Left | Middle | Right) => {
                self.remove_toast(desk, i);
                Action::None
            }
            (Hit::TvCard(i), Left) => self.tv_click_card(desk, i),
            (Hit::TvCard(i), Middle) | (Hit::TvClose(i), Left) => {
                if let Some(id) = desk.ids_on(self.taskview.as_ref().map_or(0, |t| t.desk)).get(i).copied() {
                    return Action::Close(id);
                }
                Action::None
            }
            (Hit::TvTile(i), Left) => {
                let n = desk.desktops;
                self.close_taskview(desk);
                if i < n {
                    desk.switch_to(i);
                } else {
                    desk.add_desktop(true);
                }
                Action::None
            }
            (Hit::TvAway, Left) => {
                self.close_taskview(desk);
                Action::None
            }
            (Hit::TvBack | Hit::TvForward, Left) => {
                if let Some(tv) = &mut self.taskview {
                    tv.first_tile = if hit == Hit::TvBack { tv.first_tile.saturating_sub(1) } else { tv.first_tile + 1 };
                }
                self.tv_damage(desk);
                Action::None
            }
            (Hit::Button(id), Right) => {
                let at = self.pointer;
                self.open_menu(desk, id, Some(at));
                Action::None
            }
            (Hit::Back | Hit::Forward, Left) => {
                let n = Self::bar_ids(desk).len();
                let l = self.bar_layout(desk, desk.m.screen, n);
                self.bar_first = if hit == Hit::Back { l.first.saturating_sub(1) } else { (l.first + 1).min(n.saturating_sub(l.shown)) };
                desk.damage(Self::bar(&desk.m));
                Action::None
            }
            (Hit::Yes, Left) if self.run.is_some() => {
                let line = self.run.as_ref().map(|r| r.text.trim().into()).unwrap_or_default();
                self.run_go(desk, line);
                Action::None
            }
            (Hit::No, Left) if self.run.is_some() => {
                self.close_run(desk);
                Action::None
            }
            (Hit::Yes, Left) => Action::Answer(true),
            (Hit::No, Left) => Action::Answer(false),
            (Hit::CtxRow(i), Left) => self.ctx_pick(desk, i),
            (Hit::Switcher(i), Left) => {
                let chosen = self.switcher.as_ref().and_then(|(l, _)| l.get(i).copied());
                self.set_switcher(desk, None);
                self.set_modal();
                desk.focus(chosen);
                Action::None
            }
            (Hit::StartRow(PROGRAMS), Left) => {
                self.open_flyout(desk, None);
                Action::None
            }
            (Hit::StartRow(i), Left) => self.start_pick(desk, i),
            (Hit::Flyout(i), Left) => self.program_pick(desk, i),
            (Hit::MenuRow(i), Left) => self.menu_pick(desk, i),
            (Hit::Away, _) => {
                self.close_run(desk);
                self.close_menus(desk);
                self.end_keymove(desk);
                Action::None
            }
            _ => Action::None,
        }
    }

    /// Every mouse event, after the manager handled it; `held` is what the press holds then
    /// (or held until this release). Hover and pressed looks, the menus following the
    /// pointer, icon presses and drags, and snapping a title bar dragged to an edge.
    pub fn pointer(&mut self, desk: &mut Desk, event: mouse::Event, held: Option<Held>) {
        let (x, y) = (event.x as i32, event.y as i32);
        self.pointer = (x, y);
        let ui = self.hit(desk, x, y);
        let win = if ui.is_none() { desk.hit(x, y) } else { None };
        let over = ui.map(Over::Ui).or(win.map(|(id, part)| Over::Window(id, part)));
        let hover = over.filter(|o| match o {
            Over::Window(_, part) => matches!(part, Part::Minimise | Part::Maximise | Part::Close),
            Over::Ui(h) => matches!(h, Hit::Start | Hit::Button(_)),
        });
        let down = event.buttons != 0;
        let pressed = match held {
            Some(Held::Window(id, part)) if down => hover.filter(|&h| h == Over::Window(id, part)),
            Some(Held::Ui(h)) if down => hover.filter(|&o| o == Over::Ui(h)),
            _ => None,
        };
        if hover != self.hover || pressed != self.pressed {
            for o in [self.hover, self.pressed, hover, pressed].into_iter().flatten() {
                self.damage_over(desk, o);
            }
            self.hover = hover;
            self.pressed = pressed;
        }

        if self.taskview.is_some() {
            self.tv_pointer(desk, ui, event, held);
        }

        // the menus follow the pointer
        match ui {
            Some(Hit::StartRow(i)) => {
                if let Some(st) = self.start {
                    if st.focused != Some(i) || (i == PROGRAMS) != st.flyout.is_some() {
                        let before = self.start_bounds(desk);
                        if i == PROGRAMS {
                            self.open_flyout(desk, None);
                        } else if let Some(st) = &mut self.start {
                            st.focused = Some(i);
                            st.flyout = None;
                        }
                        desk.damage(before);
                    }
                }
            }
            Some(Hit::Flyout(i)) => {
                if let Some(st) = &mut self.start {
                    if st.flyout != Some(Some(i)) {
                        st.flyout = Some(Some(i));
                        let r = self.start_bounds(desk);
                        desk.damage(r);
                    }
                }
            }
            Some(Hit::CtxRow(i)) => {
                if let Some(cm) = &mut self.ctx {
                    if cm.focused != Some(i) {
                        cm.focused = Some(i);
                        let r = with_shadow(cm.rect, &desk.m);
                        desk.damage(r);
                    }
                }
            }
            Some(Hit::MenuRow(i)) => {
                if let Some(wm) = &mut self.menu {
                    if wm.focused != Some(i) {
                        wm.focused = Some(i);
                        let r = with_shadow(wm.rect, &desk.m);
                        desk.damage(r);
                    }
                }
            }
            _ => {}
        }

        match event.action {
            mouse::Action::Down(MouseButton::Left) => {
                self.press = (x, y);
                if ui.is_none() && win.is_none() {
                    if let Some(eye) = &mut self.eye {
                        eye.click(x, y);
                    }
                }
                if let Some(Held::Ui(Hit::Icon(i))) = held {
                    desk.focus(None);
                    let old = self.icons.selected;
                    let what = self.icons.press(i, x, y, crate::pit::ticks());
                    self.damage_icons(desk, &[old, i]);
                    self.icon_action(desk, what);
                }
                if let Some((id, Part::Icon)) = win {
                    self.open_menu(desk, id, None);
                }
            }
            mouse::Action::Down(MouseButton::Right) => match (ui, win) {
                (Some(Hit::Icon(i)), _) => self.open_icon_menu(desk, i, Some((x, y))),
                (_, Some((id, Part::Title | Part::Icon))) => self.open_menu(desk, id, Some((x, y))),
                // the wallpaper
                (None, None) => self.open_ctx(desk, CtxKind::Wallpaper, CtxTarget::Wallpaper, x, y, false),
                _ => {}
            },
            mouse::Action::Move => {
                if let Some(Held::Ui(Hit::Icon(_))) = held {
                    let before = self.icons.drag;
                    let cell = deskicon::cell_at(desk.m.work(), scale(desk), x, y);
                    if self.icons.drag_to(x, y, cell) {
                        self.damage_drag(desk, before);
                        let after = self.icons.drag;
                        self.damage_drag(desk, after);
                    }
                }
                if let Some(Held::Move { id, .. }) = held {
                    let snap = Self::snap_target(desk, id, x, y);
                    self.set_snap(desk, snap);
                }
            }
            _ => {}
        }

        if !down {
            // the press is over: drop an icon, or snap the dragged window
            if self.icons.drag.is_some() {
                let before = self.icons.drag;
                let old = self.icons.pos.clone();
                let what = self.icons.release();
                self.damage_drag(desk, before);
                self.damage_moved(desk, &old);
                self.icon_action(desk, what);
            }
            if let Some((place, _)) = self.snap {
                if let Some(Held::Move { id, start }) = held {
                    desk.set_normal(id, start);
                    desk.set_place(id, place);
                }
                self.set_snap(desk, None);
            }
        }
    }

    /// Where a window whose title bar is dragged with the pointer at (`x`, `y`) snaps: the left
    /// or right half at the screen's side edges, maximised at its top. Pure.
    pub fn snap_target(desk: &Desk, id: u32, x: i32, y: i32) -> Option<(Placement, Rect)> {
        let m = desk.m;
        let place = if x <= m.screen.x {
            Placement::Left
        } else if x >= m.screen.x + m.screen.w - 1 {
            Placement::Right
        } else if y <= m.screen.y {
            Placement::Maximised
        } else {
            return None;
        };
        let normal = desk.get(id)?.normal;
        Some((place, geom::placed(&m, place, normal)))
    }

    fn set_snap(&mut self, desk: &mut Desk, snap: Option<(Placement, Rect)>) {
        if snap != self.snap {
            for (_, r) in [self.snap, snap].into_iter().flatten() {
                desk.damage(r);
            }
            self.snap = snap;
        }
    }

    fn damage_over(&self, desk: &mut Desk, o: Over) {
        match o {
            Over::Window(id, _) => {
                if let Some(w) = desk.get(id) {
                    let r = w.frame(&desk.m).title;
                    desk.damage(r);
                }
            }
            Over::Ui(_) => desk.damage(Self::bar(&desk.m)),
        }
    }

    fn damage_icons(&self, desk: &mut Desk, which: &[usize]) {
        for &i in which {
            if let Some(r) = self.icon_cell(desk, i) {
                desk.damage(r);
            }
        }
    }

    /// Damages the cells of icons whose place differs from `old`, before and after.
    fn damage_moved(&self, desk: &mut Desk, old: &[(usize, usize)]) {
        let (work, s) = (desk.m.work(), scale(desk));
        for (i, &now) in self.icons.pos.iter().enumerate() {
            if old.get(i) != Some(&now) {
                desk.damage(deskicon::cell(work, s, now.0, now.1));
                if let Some(&(c, r)) = old.get(i) {
                    desk.damage(deskicon::cell(work, s, c, r));
                }
            }
        }
    }

    fn damage_drag(&self, desk: &mut Desk, d: Option<icons::Drag>) {
        let Some(d) = d else { return };
        self.damage_icons(desk, &[d.icon]);
        if let Some((c, r)) = d.to {
            desk.damage(deskicon::cell(desk.m.work(), scale(desk), c, r));
        }
    }

    // --- Keys ---

    /// A key while a menu or a keyboard move is open: `Some` if it was taken (and what the
    /// manager should do), `None` to handle it as usual.
    pub fn key(&mut self, desk: &mut Desk, key: Key) -> Option<Action> {
        // Esc while an icon is dragged puts it back; letting go then does nothing
        if key == Key::Escape && self.icons.drag.is_some() {
            let before = self.icons.cancel_drag();
            self.damage_drag(desk, before);
            return Some(Action::None);
        }
        if self.taskview.is_some() {
            return Some(self.taskview_key(desk, key));
        }
        if self.send.is_some() {
            return Some(self.send_key(desk, key));
        }
        if self.keymove.is_some() {
            self.keymove_key(desk, key);
            return Some(Action::None);
        }
        if self.run.is_some() {
            return Some(self.run_key(desk, key));
        }
        if self.ctx.is_some() {
            return self.ctx_key(desk, key);
        }
        if self.menu.is_some() {
            return self.menu_key(desk, key);
        }
        if self.start.is_some() {
            return self.start_key(desk, key);
        }
        None
    }

    /// The question's keys: y, n, Esc (= No), Enter (the focused button); Tab and the arrows
    /// move the focus. `Some(answer)` when answered.
    pub fn question_key(&mut self, desk: &mut Desk, key: Key) -> Option<bool> {
        let q = self.question.as_mut()?;
        match key {
            Key::Char(b'y' | b'Y') => Some(true),
            Key::Char(b'n' | b'N') | Key::Escape => Some(false),
            Key::Enter => Some(q.yes),
            Key::Char(b'\t') | Key::Left | Key::Right | Key::Up | Key::Down | Key::Combo { key: Named::Tab, .. } => {
                q.yes = !q.yes;
                let r = self.dialog(desk).outer;
                desk.damage(r);
                None
            }
            _ => None,
        }
    }

    /// A key while the icons have the keyboard (no window focused).
    pub fn desktop_key(&mut self, desk: &mut Desk, key: Key) {
        if !self.icons.is_moving() {
            match key {
                // C, the Menu key and Shift+F10: the chosen icon's menu; W: the wallpaper's
                Key::Char(b'c' | b'C') | Key::Combo { key: Named::Menu, .. } => return self.open_icon_menu(desk, self.icons.selected, None),
                Key::Combo { key: Named::F(10), mods } if mods == MOD_SHIFT => return self.open_icon_menu(desk, self.icons.selected, None),
                Key::Char(b'w' | b'W') => {
                    let at = desk.m.screen.x + desk.m.px(24);
                    return self.open_ctx(desk, CtxKind::Wallpaper, CtxTarget::Wallpaper, at, desk.m.screen.y + desk.m.px(24), true);
                }
                _ => {}
            }
        }
        let (selected, old) = (self.icons.selected, self.icons.pos.clone());
        let (what, changed) = self.icons.key(key);
        if changed {
            self.damage_moved(desk, &old);
            self.damage_icons(desk, &[selected, self.icons.selected]);
        }
        self.icon_action(desk, what);
    }

    fn keymove_key(&mut self, desk: &mut Desk, key: Key) {
        let Some(mut k) = self.keymove else { return };
        let step = desk.m.px(8);
        let (dx, dy) = match key {
            Key::Left => (-step, 0),
            Key::Right => (step, 0),
            Key::Up => (0, -step),
            Key::Down => (0, step),
            Key::Enter => {
                self.end_keymove(desk);
                desk.set_normal(k.id, k.rect);
                return;
            }
            Key::Escape | Key::Close => return self.end_keymove(desk),
            _ => return,
        };
        let cells = desk.get(k.id).is_some_and(|w| w.cells);
        let m = desk.m;
        let rect = if k.size {
            k.dx += dx;
            k.dy += dy;
            geom::resize(&m, k.start, RIGHT | BOTTOM, k.dx, k.dy, cells)
        } else {
            geom::clamp_move(&m, k.rect.translate(dx, dy))
        };
        desk.damage(k.rect);
        k.rect = rect;
        desk.damage(k.rect);
        self.keymove = Some(k);
    }

    /// Alt+Space then M or S: move or size window `id` by keys.
    pub fn start_keymove(&mut self, desk: &mut Desk, id: u32, size: bool) {
        let Some(w) = desk.get(id) else { return };
        if w.place != Placement::Normal || w.minimised {
            return;
        }
        let r = w.normal;
        let title = w.frame(&desk.m).title;
        self.keymove = Some(KeyMove { id, size, start: r, dx: 0, dy: 0, rect: r });
        desk.damage(title);
        desk.damage(r);
        if desk.focused != Some(id) {
            desk.focus(Some(id));
        }
        self.set_modal();
    }

    fn end_keymove(&mut self, desk: &mut Desk) {
        if let Some(k) = self.keymove.take() {
            desk.damage(k.rect);
            if let Some(w) = desk.get(k.id) {
                let r = w.frame(&desk.m).bounds(&desk.m);
                desk.damage(r);
            }
        }
        self.set_modal();
    }

    // --- The window menu ---

    /// Opens the window menu of `id`: under its title-bar icon, or at the pointer (`at`).
    pub fn open_menu(&mut self, desk: &mut Desk, id: u32, at: Option<(i32, i32)>) {
        self.close_menus(desk);
        self.end_keymove(desk);
        let Some(win) = desk.get(id) else { return };
        let s = scale(desk);
        let entries = Self::menu_entries(win);
        let (w, h) = menu::size(&self.text(s, None), s, &entries);
        let f = win.frame(&desk.m);
        let (x, y) = at.unwrap_or(if f.title.is_empty() { (f.outer.x, f.outer.y) } else { (f.icon(&desk.m).x, f.title.y + f.title.h) });
        let rect = menu::place(desk.m.screen, x, y, w, h);
        let focused = if at.is_none() { menu::first(&entries) } else { None };
        self.menu = Some(WinMenu { id, rect, focused });
        desk.damage(with_shadow(rect, &desk.m));
        if desk.focused != Some(id) {
            desk.focus(Some(id));
        }
        self.set_modal();
    }

    fn menu_key(&mut self, desk: &mut Desk, key: Key) -> Option<Action> {
        let wm = self.menu?;
        let Some(win) = desk.get(wm.id) else {
            self.close_menus(desk);
            return None;
        };
        let entries = Self::menu_entries(win);
        let focused = match key {
            Key::Up => menu::step(&entries, wm.focused, false),
            Key::Down => menu::step(&entries, wm.focused, true),
            Key::Home => menu::first(&entries),
            Key::End => menu::last(&entries),
            Key::Enter => return Some(wm.focused.map_or(Action::None, |i| self.menu_pick(desk, i))),
            Key::Escape | Key::Close => {
                self.close_menus(desk);
                return Some(Action::None);
            }
            Key::Char(c) => match menu::by_key(&entries, c) {
                Some(i) => return Some(self.menu_pick(desk, i)),
                None => wm.focused,
            },
            _ if super::command(key).is_some() => {
                // a desktop key closes the menu and does what it does
                self.close_menus(desk);
                return None;
            }
            _ => wm.focused,
        };
        if let Some(m) = &mut self.menu {
            m.focused = focused;
        }
        desk.damage(with_shadow(wm.rect, &desk.m));
        Some(Action::None)
    }

    fn menu_pick(&mut self, desk: &mut Desk, i: usize) -> Action {
        let Some((id, rect)) = self.menu.map(|wm| (wm.id, wm.rect)) else { return Action::None };
        self.close_menus(desk);
        let Some(win) = desk.get(id) else { return Action::None };
        if !matches!(Self::menu_entries(win).get(i), Some(menu::Entry::Item { disabled: false, .. })) {
            return Action::None;
        }
        match i {
            RESTORE => desk.set_place(id, Placement::Normal),
            MOVE => self.start_keymove(desk, id, false),
            SIZE => self.start_keymove(desk, id, true),
            MINIMISE => desk.minimise(id),
            MAXIMISE => desk.set_place(id, Placement::Maximised),
            MOVE_TO => {
                // the desktops to choose from, beside the menu at the row's height
                let from = desk.get(id).map_or(0, |w| w.desktop);
                let (x, y) = (rect.x + rect.w - desk.m.px(8), rect.y + desk.m.px(4 + 5 * menu::ROW + menu::SEPARATOR));
                self.open_ctx(desk, CtxKind::MoveTo { n: desk.desktops, from }, CtxTarget::MoveWindow(id), x, y, true);
            }
            CLOSE => return Action::Close(id),
            _ => {}
        }
        Action::None
    }

    /// Closes the window menu and the Start menu.
    pub fn close_menus(&mut self, desk: &mut Desk) {
        if let Some(wm) = self.menu.take() {
            desk.damage(with_shadow(wm.rect, &desk.m));
        }
        if let Some(cm) = self.ctx.take() {
            desk.damage(with_shadow(cm.rect, &desk.m));
        }
        if self.start.is_some() {
            let r = self.start_bounds(desk);
            desk.damage(r);
            desk.damage(Self::bar(&desk.m));
            self.start = None;
        }
        self.set_modal();
    }

    // --- Context menus ---

    /// Opens a context menu with its corner at (`x`, `y`); `keys`: the first row is focused.
    pub fn open_ctx(&mut self, desk: &mut Desk, kind: CtxKind, target: CtxTarget, x: i32, y: i32, keys: bool) {
        self.close_menus(desk);
        self.end_keymove(desk);
        self.close_run(desk);
        let s = scale(desk);
        let rows = context::rows(kind);
        let entries = context::entries(&rows);
        let (w, h) = menu::size(&self.text(s, None), s, &entries);
        let rect = menu::place(desk.m.screen, x, y, w, h);
        let focused = if keys { menu::first(&entries) } else { None };
        self.ctx = Some(Ctx { target, rows, rect, focused });
        desk.damage(with_shadow(rect, &desk.m));
        self.set_modal();
    }

    /// The menu of desktop icon `i`: choosing it first. `at`: the pointer, or under the icon.
    pub fn open_icon_menu(&mut self, desk: &mut Desk, i: usize, at: Option<(i32, i32)>) {
        use crate::desktop::home::Kind;
        let Some(icon) = self.icons.list.get(i) else { return };
        let (edit, bmp) = match icon.kind {
            Kind::File(t) => (t != FileType::Dir, t == FileType::Image),
            _ => (false, false),
        };
        let old = self.icons.selected;
        self.icons.selected = i;
        self.damage_icons(desk, &[old, i]);
        desk.focus(None);
        let (x, y) = at.or_else(|| self.icon_cell(desk, i).map(|c| (c.x + c.w / 2, c.y + c.h / 2))).unwrap_or((0, 0));
        self.open_ctx(desk, CtxKind::Icon { edit, bmp }, CtxTarget::Icon(i), x, y, at.is_none());
    }

    /// A Files window asked for its menu at (`x`, `y`) in its client.
    pub fn files_menu(&mut self, desk: &mut Desk, slot: usize, x: i32, y: i32, flags: u8) {
        let Some(w) = desk.by_task(crate::task::id_of(slot)).and_then(|id| desk.get(id)) else { return };
        let c = w.frame(&desk.m).client;
        let (kind, keys) = context::files_kind(flags);
        self.open_ctx(desk, kind, CtxTarget::Files(slot), c.x + x, c.y + y, keys);
    }

    fn ctx_key(&mut self, desk: &mut Desk, key: Key) -> Option<Action> {
        let cm = self.ctx.clone()?;
        let entries = context::entries(&cm.rows);
        let focused = match key {
            Key::Up => menu::step(&entries, cm.focused, false),
            Key::Down => menu::step(&entries, cm.focused, true),
            Key::Home => menu::first(&entries),
            Key::End => menu::last(&entries),
            Key::Enter => return Some(cm.focused.map_or(Action::None, |i| self.ctx_pick(desk, i))),
            Key::Escape | Key::Close => {
                self.close_menus(desk);
                return Some(Action::None);
            }
            Key::Char(c) => match menu::by_key(&entries, c) {
                Some(i) => return Some(self.ctx_pick(desk, i)),
                None => cm.focused,
            },
            _ if super::command(key).is_some() => {
                self.close_menus(desk);
                return None;
            }
            _ => cm.focused,
        };
        if let Some(c) = &mut self.ctx {
            c.focused = focused;
        }
        desk.damage(with_shadow(cm.rect, &desk.m));
        Some(Action::None)
    }

    /// Carries out row `i` of the open context menu.
    fn ctx_pick(&mut self, desk: &mut Desk, i: usize) -> Action {
        let Some(cm) = self.ctx.clone() else { return Action::None };
        self.close_menus(desk);
        let Some(act) = context::pick(&cm.rows, i) else { return Action::None };
        let icon = match cm.target {
            CtxTarget::Icon(n) => n,
            _ => self.icons.selected,
        };
        match act {
            CtxAct::IconOpen => {
                self.icons.selected = icon;
                self.desktop_key(desk, Key::Enter);
            }
            CtxAct::IconEdit => {
                self.icons.selected = icon;
                self.desktop_key(desk, Key::Char(b'e'));
            }
            CtxAct::IconWallpaper => {
                if icon < self.icons.list.len() {
                    let path = self.icons.path(icon);
                    report(super::wallpaper::set(&path).map_err(CmdError::Message));
                }
            }
            CtxAct::Arrange => self.desktop_key(desk, Key::Char(b'a')),
            CtxAct::Refresh => self.desktop_key(desk, Key::Char(b'r')),
            CtxAct::NewTerminal => report(launch::launch(Launch::Terminal(String::from(DESKTOP_DIR))).map(drop)),
            CtxAct::NewPaint => report(launch::launch(Launch::Paint(None)).map(drop)),
            CtxAct::MoveTo(d) => {
                if let CtxTarget::MoveWindow(id) = cm.target {
                    desk.move_window(id, d);
                }
            }
            CtxAct::MoveToNew => {
                if let CtxTarget::MoveWindow(id) = cm.target {
                    match desk.add_desktop(false) {
                        Some(d) => {
                            desk.move_window(id, d);
                        }
                        None => self.show_label(desk, String::from("at most 8 desktops")),
                    }
                }
            }
            CtxAct::Send(key) => {
                if let CtxTarget::Files(slot) = cm.target {
                    if crate::task::is_alive(slot) {
                        input::push(slot, key);
                    }
                }
            }
        }
        Action::None
    }

    // --- The Run box ---

    /// Alt+R, Win+R: shows the Run box, or hides it.
    pub fn toggle_run(&mut self, desk: &mut Desk) {
        if self.run.is_some() {
            self.close_run(desk);
            return;
        }
        if self.question.is_some() || self.switcher.is_some() {
            return;
        }
        self.close_menus(desk);
        self.end_keymove(desk);
        self.run = Some(RunBox::new(self.run_history.clone()));
        let r = self.run_layout(desk).outer;
        desk.damage(with_shadow(r, &desk.m));
        self.set_modal();
    }

    pub fn close_run(&mut self, desk: &mut Desk) {
        if self.run.is_some() {
            let r = self.run_layout(desk).outer;
            desk.damage(with_shadow(r, &desk.m));
            self.run = None;
            self.set_modal();
        }
    }

    fn run_key(&mut self, desk: &mut Desk, key: Key) -> Action {
        if super::command(key) == Some(Command::Run) {
            self.close_run(desk);
            return Action::None;
        }
        let Some(run) = self.run.as_mut() else { return Action::None };
        match run.key(key) {
            runbox::Act::None => {
                let r = self.run_layout(desk).outer;
                desk.damage(with_shadow(r, &desk.m));
            }
            runbox::Act::Close => self.close_run(desk),
            runbox::Act::Run(line) => self.run_go(desk, line),
        }
        Action::None
    }

    /// Runs a line of the Run box as `start` runs a name; a problem stays in the box, under the
    /// line.
    fn run_go(&mut self, desk: &mut Desk, line: String) {
        if line.is_empty() {
            return;
        }
        let result = runbox::resolve(&line).and_then(|what| match what {
            runbox::Line::Open(path, args) => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                crate::desktop::open(&path, &args, DESKTOP_DIR, false).map(drop).map_err(|e| match e {
                    CmdError::Message(m) => m,
                    _ => format!("{path}: could not run it"),
                })
            }
            // `clock &`: a background job, found as the shell finds it from /desktop
            runbox::Line::Job(words) => {
                let words: Vec<&str> = words.iter().map(String::as_str).collect();
                crate::shell::Shell::with_cwd(DESKTOP_DIR).start_job(&words).map(drop).map_err(|e| match e {
                    CmdError::Message(m) => m,
                    _ => String::from("could not start it"),
                })
            }
        });
        match result {
            Ok(()) => {
                runbox::remember(&mut self.run_history, &line);
                self.close_run(desk);
            }
            Err(message) => {
                if let Some(run) = &mut self.run {
                    run.message = message;
                }
                let r = self.run_layout(desk).outer;
                desk.damage(with_shadow(r, &desk.m));
            }
        }
    }

    // --- The Start menu ---

    /// Alt+S, Win, Ctrl+Esc (`from_keys`: the first row has the focus) and the Start button:
    /// opens the Start menu, or closes it.
    pub fn toggle_start(&mut self, desk: &mut Desk, from_keys: bool) {
        if self.start.is_some() {
            self.close_menus(desk);
            return;
        }
        self.close_menus(desk);
        self.end_keymove(desk);
        self.close_taskview(desk);
        self.load_programs();
        let focused = if from_keys { startmenu::navigate(&startmenu::M1_ROWS, None, startmenu::Nav::Home) } else { None };
        self.start = Some(Start { focused, flyout: None, first: 0, flyout_first: 0 });
        let r = self.start_bounds(desk);
        desk.damage(r);
        desk.damage(Self::bar(&desk.m));
        self.set_modal();
    }

    /// The runnable files of `/programs`, one per name (`.vex` before `.v` before `.asm`, the
    /// order `start` looks in), sorted by name.
    fn load_programs(&mut self) {
        let entries = crate::fs::with(|fs| fs.read_dir("/programs")).unwrap_or_default();
        let rank = |t: FileType| match t {
            FileType::Exe => 0,
            FileType::Script => 1,
            _ => 2,
        };
        let mut list: Vec<(String, String, u8)> = Vec::new();
        for e in entries.iter().filter(|e| !e.is_dir && e.file_type().is_runnable()) {
            let stem = e.name.rsplit_once('.').map_or(e.name.as_str(), |(s, _)| s);
            let r = rank(e.file_type());
            let path = format!("/programs/{}", e.name);
            match list.iter_mut().find(|(n, ..)| n == stem) {
                Some(item) if r < item.2 => *item = (String::from(stem), path, r),
                Some(_) => {}
                None => list.push((String::from(stem), path, r)),
            }
        }
        list.sort_by(|a, b| a.0.cmp(&b.0));
        self.programs = list.into_iter().map(|(n, p, _)| (n, p)).collect();
    }

    fn open_flyout(&mut self, desk: &mut Desk, focused: Option<usize>) {
        let before = self.start_bounds(desk);
        if let Some(st) = &mut self.start {
            st.focused = Some(PROGRAMS);
            st.flyout = Some(focused);
            st.flyout_first = 0;
        }
        let after = self.start_bounds(desk);
        desk.damage(join(before, after));
    }

    fn start_key(&mut self, desk: &mut Desk, key: Key) -> Option<Action> {
        use startmenu::Nav;
        if super::command(key) == Some(Command::StartMenu) {
            self.close_menus(desk);
            return Some(Action::None);
        }
        let before = self.start_bounds(desk);
        let st = self.start?;
        let s = scale(desk);
        if let Some(fo) = st.flyout {
            let flyout_rect = self.flyout_rect(desk, &st);
            let programs = core::mem::take(&mut self.programs);
            let rows = Self::flyout_rows(&programs);
            let nav = |k| startmenu::navigate(&rows, fo, k);
            let next = match key {
                Key::Up => Some(nav(Nav::Up)),
                Key::Down => Some(nav(Nav::Down)),
                Key::Home => Some(nav(Nav::Home)),
                Key::End => Some(nav(Nav::End)),
                Key::Char(c) if c.is_ascii_alphanumeric() => Some(nav(Nav::Letter(c))),
                _ => None,
            };
            let first = next.flatten().map(|i| startmenu::first_showing(flyout_rect, s, &rows, st.flyout_first, i));
            drop(rows);
            self.programs = programs;
            if let Some(next) = next {
                if let Some(st) = &mut self.start {
                    st.flyout = Some(next);
                    st.flyout_first = first.unwrap_or(st.flyout_first);
                }
                desk.damage(before);
                return Some(Action::None);
            }
            return match key {
                Key::Left | Key::Escape => {
                    if let Some(st) = &mut self.start {
                        st.flyout = None;
                    }
                    desk.damage(before);
                    Some(Action::None)
                }
                Key::Enter | Key::Right => Some(fo.map_or(Action::None, |i| self.program_pick(desk, i))),
                _ if super::command(key).is_some() => {
                    self.close_menus(desk);
                    None
                }
                _ => Some(Action::None),
            };
        }
        let rows = &startmenu::M1_ROWS;
        let nav = |k| startmenu::navigate(rows, st.focused, k);
        let next = match key {
            Key::Up => nav(Nav::Up),
            Key::Down => nav(Nav::Down),
            Key::Home => nav(Nav::Home),
            Key::End => nav(Nav::End),
            Key::Char(c) if c.is_ascii_alphanumeric() => nav(Nav::Letter(c)),
            Key::Escape | Key::Close => {
                self.close_menus(desk);
                return Some(Action::None);
            }
            Key::Right | Key::Enter if st.focused == Some(PROGRAMS) => {
                self.open_flyout(desk, Some(0));
                return Some(Action::None);
            }
            Key::Enter => return Some(st.focused.map_or(Action::None, |i| self.start_pick(desk, i))),
            _ if super::command(key).is_some() => {
                self.close_menus(desk);
                return None;
            }
            _ => st.focused,
        };
        let first = next.map_or(st.first, |i| startmenu::first_showing(self.start_rect(desk), s, rows, st.first, i));
        if let Some(st) = &mut self.start {
            st.focused = next;
            st.first = first;
        }
        desk.damage(before);
        Some(Action::None)
    }

    /// Runs Start menu row `i` (the menu closes).
    pub fn start_pick(&mut self, desk: &mut Desk, i: usize) -> Action {
        self.close_menus(desk);
        let open = |what| report(launch::launch(what).map(drop));
        match i {
            TERMINAL => open(Launch::Terminal(String::from("/"))),
            FILES => open(Launch::Files(String::from("/"))),
            EDITOR => open(Launch::TextEditor(None)),
            PAINT => open(Launch::Paint(None)),
            DEMO_3D => open(Launch::Demo3d(crate::demo3d::Scene::Cube)),
            TASK_MANAGER => open(Launch::TaskManager),
            DOCUMENTS => open(Launch::Files(String::from(DESKTOP_DIR))),
            PICTURES => open(Launch::Files(String::from("/pictures"))),
            MANUAL => open(Launch::TextEditor(Some(String::from("/docs/index.txt")))),
            LEAVE => super::request(super::Request::Leave),
            RESTART => {
                let text = self.leaving_question(desk, "Restart", String::from("Restart the computer? (y/n)"));
                self.ask_mine(desk, Asked::Restart, text)
            }
            SHUT_DOWN => {
                let text = self.leaving_question(desk, "Shut down", String::from("Shut down the computer? (y/n)"));
                self.ask_mine(desk, Asked::ShutDown, text)
            }
            _ => {}
        }
        Action::None
    }

    /// The question before leaving the desktop, Restart or Shut down (`go`): `plain`, or with
    /// windows whose apps have unsaved changes, one that names them (`unsaved_question`). y
    /// goes on (their tasks are closed, the changes lost), n changes nothing.
    pub fn leaving_question(&self, desk: &Desk, go: &str, plain: String) -> String {
        let titles = super::unsaved_titles(desk);
        if titles.is_empty() {
            return plain;
        }
        let s = scale(desk);
        unsaved_question(&self.text(s, None), s, &titles, go)
    }

    fn program_pick(&mut self, desk: &mut Desk, i: usize) -> Action {
        let path = self.programs.get(i).map(|(_, p)| p.clone());
        self.close_menus(desk);
        if let Some(path) = path {
            report(launch::launch(Launch::Open(path)).map(drop));
        }
        Action::None
    }

    fn ask_mine(&mut self, desk: &mut Desk, what: Asked, text: String) {
        self.asked = Some(what);
        self.ask(desk, text);
        self.set_modal();
    }

    /// The answer to a question the look asked itself (the manager's own go to the manager):
    /// Restart and Shut down run `shutdown -r` and `shutdown`.
    pub fn answered(&mut self, yes: bool) {
        let line = match (self.asked.take(), yes) {
            (Some(Asked::Restart), true) => "shutdown -r",
            (Some(Asked::ShutDown), true) => "shutdown",
            _ => return,
        };
        let mut out = String::new();
        let _ = crate::shell::Shell::new().execute(line, &mut out);
    }

    /// Carries out what the icons ask for.
    fn icon_action(&mut self, desk: &mut Desk, what: IconAction) {
        let result = match what {
            IconAction::None | IconAction::Quit | IconAction::QuitNow => Ok(()),
            IconAction::NewTerminal => launch::launch(Launch::Terminal(String::from(DESKTOP_DIR))).map(drop),
            // R: read the folder again
            IconAction::Enter(folder) if folder == DESKTOP_DIR => {
                self.icons.load();
                desk.damage(desk.m.work());
                Ok(())
            }
            IconAction::Enter(folder) => launch::launch(Launch::Files(folder)).map(drop),
            IconAction::Open(path) => launch::launch(Launch::Open(path)).map(drop),
            IconAction::Edit(path) => crate::desktop::open(&path, &[], DESKTOP_DIR, true).map(drop),
            IconAction::Paint(file) => launch::launch(Launch::Paint(file)).map(drop),
            IconAction::SaveLayout(places) => Icons::save(&places).map_err(CmdError::Message),
        };
        report(result);
    }

    // --- The manager's other hooks ---

    /// Called every step: the theme, the clock, the icon grid, the taskbar's scrolling, menus
    /// of windows that went.
    pub fn tick(&mut self, desk: &mut Desk) {
        let generation = crate::display::generation();
        if generation != self.generation {
            self.generation = generation;
            self.look = self.theme().look();
            desk.damage_all();
        }
        self.follow_wallpaper(desk);
        let grid = deskicon::grid(desk.m.work(), scale(desk));
        if grid != self.icons.grid {
            self.icons.set_grid(grid);
            desk.damage(desk.m.work());
        }
        let clock = clock_lines(&self.theme(), crate::clock::now());
        if clock != self.clock {
            self.clock = clock;
            // the clock's width may move the buttons too
            desk.damage(Self::bar(&desk.m));
        }
        // bring the focused window's button into view when the focus or the windows change;
        // otherwise the strip stays where the arrows scrolled it
        let ids = Self::bar_ids(desk);
        let l = self.bar_layout(desk, desk.m.screen, ids.len());
        let seen = (desk.focused, ids.len());
        let first = match desk.focused.and_then(|f| ids.iter().position(|&id| id == f)) {
            Some(i) if seen != self.bar_seen => l.first_showing(i),
            _ => l.first,
        };
        self.bar_seen = seen;
        if first != self.bar_first {
            self.bar_first = first;
            desk.damage(Self::bar(&desk.m));
        }
        if self.menu.is_some_and(|wm| desk.get(wm.id).is_none()) {
            self.close_menus(desk);
        }
        if self.label.as_ref().is_some_and(|l| crate::pit::ticks() >= l.until) {
            self.clear_label(desk);
        }
        self.follow_jobs(desk);
        if self.send.is_some_and(|id| desk.get(id).is_none()) {
            self.end_send(desk);
        }
        if self.taskview.is_some() && self.fit_taskview(desk) {
            self.tv_damage(desk);
        }
        if self.keymove.is_some_and(|k| desk.get(k.id).is_none_or(|w| w.place != Placement::Normal || w.minimised)) {
            self.end_keymove(desk);
        }
        if matches!(self.hover, Some(Over::Window(id, _)) if desk.get(id).is_none()) {
            self.hover = None;
        }
        if self.icons.drag.is_none() && self.icons.selected >= self.icons.list.len() {
            self.icons.selected = 0;
        }
    }

    /// The tray's job count, and the toasts: new ones for jobs that ended, gone when their time
    /// is up. Every change damages what it covers.
    fn follow_jobs(&mut self, desk: &mut Desk) {
        let jobs = crate::task::running_jobs();
        if jobs != self.jobs {
            self.jobs = jobs;
            // the count's width may move the buttons too
            desk.damage(Self::bar(&desk.m));
        }
        let now = crate::pit::ticks();
        let before = self.toasts_bounds(desk);
        let count = self.toasts.len();
        self.toasts.retain(|t| now < t.until);
        if self.toasts.len() != count {
            desk.damage(before);
        }
        for (title, text) in super::progwin::take_toasts() {
            self.add_toast(desk, ToastItem { title, text, error: true, until: now + TOAST_TICKS });
        }
        for f in crate::task::take_job_toasts() {
            self.add_toast(
                desk,
                ToastItem {
                    title: String::from(f.name()),
                    text: crate::job::toast_text(&f),
                    error: crate::job::toast_is_error(&f),
                    until: now + TOAST_TICKS,
                },
            );
        }
    }

    /// Shows a toast above the others (the oldest of three goes), and damages what it covers.
    pub fn add_toast(&mut self, desk: &mut Desk, item: ToastItem) {
        let before = self.toasts_bounds(desk);
        if self.toasts.len() == toast::MAX {
            self.toasts.remove(0);
        }
        self.toasts.push(item);
        desk.damage(before);
        desk.damage(self.toasts_bounds(desk));
    }

    /// What the toasts on show (and their shadows) cover.
    fn toasts_bounds(&self, desk: &Desk) -> Rect {
        toast::bounds(desk.m.work(), scale(desk), self.toasts.len())
    }

    fn remove_toast(&mut self, desk: &mut Desk, i: usize) {
        if i < self.toasts.len() {
            let before = self.toasts_bounds(desk);
            self.toasts.remove(i);
            desk.damage(before);
        }
    }

    /// Makes the wallpaper picture again when `theme wallpaper`, `wallpaper.mode`, the palette's
    /// black or the screen's size changed. The old one is freed first; a picture that cannot be
    /// shown leaves the desktop black and says why on the manager's screen (`theme wallpaper`
    /// says it in the terminal).
    fn follow_wallpaper(&mut self, desk: &mut Desk) {
        if self.fixed {
            return;
        }
        let t = theme::current();
        let key = picture::Key {
            wallpaper: t.wallpaper,
            mode: t.wallpaper_mode,
            black: self.look.black,
            width: desk.m.screen.w.max(0) as usize,
            height: desk.m.screen.h.max(0) as usize,
        };
        if self.wall_key == Some(key) {
            return;
        }
        self.wall_key = Some(key);
        self.wall = None;
        // an open Task View's tiles make theirs again from the new one
        self.tv_wall = None;
        // `theme wallpaper` waits for this result instead of judging the memory itself
        picture::forget();
        let mut problem = None;
        if let Some(path) = key.wallpaper.path() {
            match picture::prepare(path, key.mode, key.width, key.height, key.black) {
                Ok(p) => self.wall = Some(p),
                Err(e) => {
                    crate::println!("wallpaper: {}", picture::problem(path, &e));
                    problem = Some(e);
                }
            }
        }
        picture::made(key.wallpaper, key.mode, problem);
        desk.damage_all();
    }

    /// Keeps the eye wallpaper in step with `theme wallpaper`: made when it is set, made again
    /// when the work area, the text cell or the `eye.*` colours change, dropped when something
    /// else is the wallpaper; then moved on to `now_ms`, looking at the pointer.
    pub fn follow_eye(&mut self, desk: &mut Desk, now_ms: u64) {
        let t = self.theme();
        let work = desk.m.work();
        if self.fixed || t.wallpaper != theme::Wallpaper::Eye {
            if self.eye.take().is_some() {
                desk.damage(work);
            }
            return;
        }
        let colors = t.eye_colors();
        if !self.eye.as_ref().is_some_and(|e| e.fits(work, desk.m.cell, &colors)) {
            self.eye = super::eyelayer::EyeLayer::new(work, desk.m.cell, colors, now_ms as u32 ^ 0x5EED);
            desk.damage(work);
        }
        let pointer = self.pointer;
        if let Some(eye) = &mut self.eye {
            eye.step(desk, now_ms, pointer);
        }
    }

    /// Asks a y/n question (it takes the keyboard until answered). Everything behind is
    /// dimmed, so all of it is drawn again.
    pub fn ask(&mut self, desk: &mut Desk, text: String) {
        self.close_run(desk);
        self.close_menus(desk);
        self.end_keymove(desk);
        self.close_taskview(desk);
        self.end_send(desk);
        self.question = Some(Question { text, yes: false });
        desk.damage_all();
    }

    /// Takes the question away.
    pub fn unask(&mut self, desk: &mut Desk) {
        if self.question.take().is_some() {
            desk.damage_all();
        }
    }

    /// Shows, moves or hides the Alt+Tab cards.
    pub fn set_switcher(&mut self, desk: &mut Desk, switcher: Option<(Vec<u32>, usize)>) {
        if switcher.is_some() {
            self.close_menus(desk);
            self.end_keymove(desk);
        }
        let old = self.switcher_bounds(desk);
        if switcher.is_none() {
            self.switcher_thumbs = Vec::new();
        } else {
            self.close_taskview(desk);
        }
        self.switcher = switcher;
        let new = self.switcher_bounds(desk);
        desk.damage(join(old, new));
    }

    /// Windows came, went, or changed (order, focus, title, state): called by the compositor
    /// before a frame. Damages what shows them outside their frames: the taskbar, the cards,
    /// and the chosen icon (its focus ring shows while no window has the keyboard).
    pub fn windows_changed(&self, desk: &mut Desk) {
        desk.damage(Self::bar(&desk.m));
        let cards = self.switcher_bounds(desk);
        desk.damage(cards);
        if let Some(r) = self.icon_cell(desk, self.icons.selected) {
            desk.damage(r);
        }
        if self.taskview.is_some() {
            desk.damage(desk.m.work());
        }
    }

    // --- Desktops and the Task View (M3) ---

    /// Shows `text` in the label box for 1.5 s (replacing what is there).
    pub fn show_label(&mut self, desk: &mut Desk, text: String) {
        self.set_label(desk, Some(Label { text, until: crate::pit::ticks() + LABEL_TICKS }));
    }

    fn clear_label(&mut self, desk: &mut Desk) {
        self.set_label(desk, None);
    }

    fn set_label(&mut self, desk: &mut Desk, label: Option<Label>) {
        let old = self.label.as_ref().map(|l| self.label_bounds(desk, l));
        let new = label.as_ref().map(|l| self.label_bounds(desk, l));
        self.label = label;
        for r in [old, new].into_iter().flatten() {
            desk.damage(r);
        }
    }

    /// The label's box: its text + 48 u wide, 40 u tall, centred across the work area with its
    /// middle at 2/3 of its height.
    pub fn label_rect(&self, desk: &Desk, label: &Label) -> Rect {
        let s = scale(desk);
        let w = self.text(s, None).width(Weight::Regular, label.text.as_bytes()) + s.px(48);
        let h = s.px(40);
        let work = desk.m.work();
        Rect::new(work.x + (work.w - w) / 2, work.y + work.h * 2 / 3 - h / 2, w, h)
    }

    fn label_bounds(&self, desk: &Desk, label: &Label) -> Rect {
        with_shadow(self.label_rect(desk, label), &desk.m)
    }

    /// Goes to desktop `d` (from 0) and shows its name.
    fn go_to(&mut self, desk: &mut Desk, d: usize) {
        desk.switch_to(d);
        self.show_label(desk, super::desktop_name(d));
    }

    /// Alt+1 to Alt+8, Alt+, and Alt+., Alt+N: switch desktops, or say why not.
    pub fn desktop_command(&mut self, desk: &mut Desk, c: Command) {
        let (n, cur) = (desk.desktops, desk.current);
        match c {
            Command::GoToDesktop(k) if (k as usize) <= n && k > 0 => self.go_to(desk, k as usize - 1),
            Command::GoToDesktop(k) => self.show_label(desk, format!("no desktop {k}")),
            Command::PrevDesktop => self.go_to(desk, (cur + n - 1) % n),
            Command::NextDesktop => self.go_to(desk, (cur + 1) % n),
            Command::NewDesktop => match desk.add_desktop(true) {
                Some(d) => self.show_label(desk, super::desktop_name(d)),
                None => self.show_label(desk, format!("at most {} desktops", super::MAX_DESKTOPS)),
            },
            _ => {}
        }
    }

    /// Alt+D: the next number sends window `id` to that desktop.
    pub fn start_send(&mut self, desk: &mut Desk, id: u32) {
        if desk.get(id).is_none() {
            return;
        }
        self.close_menus(desk);
        self.end_keymove(desk);
        self.send = Some(id);
        let text = format!("Send to desktop: 1 to {}", desk.desktops);
        self.set_label(desk, Some(Label { text, until: u64::MAX }));
        self.set_modal();
    }

    fn end_send(&mut self, desk: &mut Desk) {
        if self.send.take().is_some() {
            self.clear_label(desk);
            self.set_modal();
        }
    }

    fn send_key(&mut self, desk: &mut Desk, key: Key) -> Action {
        let Some(id) = self.send else { return Action::None };
        self.end_send(desk);
        if let Key::Char(c @ b'1'..=b'8') | Key::Alt(c @ b'1'..=b'8') = key {
            let d = (c - b'0') as usize;
            if d <= desk.desktops {
                desk.move_window(id, d - 1);
            } else {
                self.show_label(desk, format!("no desktop {d}"));
            }
        }
        Action::None
    }

    // The Task View

    fn tv_params(desk: &Desk, tv: &TaskView) -> gtv::Params {
        gtv::Params {
            screen: (desk.m.screen.w, desk.m.screen.h),
            desktops: desk.desktops,
            windows: desk.ids_on(tv.desk).len(),
            first_tile: tv.first_tile,
            first_row: tv.first_row,
        }
    }

    /// The open Task View's layout.
    pub fn taskview_layout(&self, desk: &Desk) -> Option<gtv::Layout> {
        let tv = self.taskview.as_ref()?;
        Some(gtv::Layout::new(desk.m.work(), scale(desk), Self::tv_params(desk, tv)))
    }

    fn tv_hit(&self, desk: &Desk, tv: &TaskView, x: i32, y: i32) -> Hit {
        let l = gtv::Layout::new(desk.m.work(), scale(desk), Self::tv_params(desk, tv));
        if let Some(i) = l.card_at(x, y) {
            let on_close = l.close(i).is_some_and(|r| r.contains(x, y));
            return if on_close && tv.close_shown(i) { Hit::TvClose(i) } else { Hit::TvCard(i) };
        }
        if let Some(i) = l.tile_at(x, y) {
            return Hit::TvTile(i);
        }
        if l.back.is_some_and(|r| r.contains(x, y)) {
            return Hit::TvBack;
        }
        if l.forward.is_some_and(|r| r.contains(x, y)) {
            return Hit::TvForward;
        }
        Hit::TvAway
    }

    /// Everything the Task View covers is drawn again.
    fn tv_damage(&self, desk: &mut Desk) {
        desk.damage(desk.m.work());
    }

    /// Alt+V, Win+Tab and the taskbar button: opens the Task View, or closes it.
    pub fn toggle_taskview(&mut self, desk: &mut Desk) {
        if self.taskview.is_some() {
            self.close_taskview(desk);
            return;
        }
        if self.question.is_some() || self.switcher.is_some() {
            return;
        }
        self.close_menus(desk);
        self.end_keymove(desk);
        self.close_run(desk);
        self.end_send(desk);
        let ids = desk.ids_on(desk.current);
        let focused = desk.focused.and_then(|f| ids.iter().position(|&i| i == f));
        self.taskview = Some(TaskView::new(desk.current, !ids.is_empty(), focused));
        self.clear_label(desk);
        self.sync_taskview(desk);
        self.tv_damage(desk);
        self.set_modal();
    }

    pub fn close_taskview(&mut self, desk: &mut Desk) {
        if self.taskview.take().is_some() {
            self.tv_wall = None;
            self.tv_damage(desk);
            self.set_modal();
        }
    }

    /// `fit_taskview` after the view's own state changed (a key, the pointer): it is drawn again.
    fn sync_taskview(&mut self, desk: &mut Desk) {
        self.fit_taskview(desk);
        self.tv_damage(desk);
    }

    /// Keeps the Task View's choice inside what exists, scrolled so that it shows, and makes the
    /// wallpaper at a tile's size when it changed. True if any of that moved. Called every step
    /// (`tick`), so it damages nothing itself: drawing the whole view 100 times a second would
    /// keep the manager busy for as long as the view is open. Windows that come, go or change
    /// damage it through `windows_changed`, new thumbnails through `run.rs`.
    fn fit_taskview(&mut self, desk: &mut Desk) -> bool {
        let Some(mut tv) = self.taskview.take() else { return false };
        let state = |tv: &TaskView| (tv.desk, tv.tile, tv.card, tv.grid, tv.sending, tv.first_tile, tv.first_row);
        let before = state(&tv);
        let wall_before = self.tv_wall.as_ref().map(|t| (t.w, t.h));
        let (n, count) = (desk.desktops, desk.ids_on(tv.desk).len());
        tv.clamp(n, count);
        let work = desk.m.work();
        let s = scale(desk);
        let l = gtv::Layout::new(work, s, Self::tv_params(desk, &tv));
        tv.first_tile = if tv.tile != tv.tile_shown { l.first_tile_showing(tv.tile) } else { l.first_tile };
        tv.first_row = if tv.card != tv.card_shown { l.first_row_showing(tv.card) } else { l.first_row };
        tv.tile_shown = tv.tile;
        tv.card_shown = tv.card;
        let l = gtv::Layout::new(work, s, Self::tv_params(desk, &tv));
        let (tw, th) = l.tile_size();
        let size = (tw as usize, th as usize);
        if self.tv_wall.as_ref().map(|t| (t.w, t.h)) != Some(size) {
            self.tv_wall = self.wall.as_ref().and_then(|p| tile_wallpaper(p, size, self.look.black));
        }
        let changed = state(&tv) != before || self.tv_wall.as_ref().map(|t| (t.w, t.h)) != wall_before;
        self.taskview = Some(tv);
        changed
    }

    fn tv_click_card(&mut self, desk: &mut Desk, i: usize) -> Action {
        let Some(tv) = &self.taskview else { return Action::None };
        if tv.drag.is_some() {
            return Action::None;
        }
        let id = desk.ids_on(tv.desk).get(i).copied();
        self.close_taskview(desk);
        if let Some(id) = id {
            desk.focus(Some(id));
        }
        Action::None
    }

    fn taskview_key(&mut self, desk: &mut Desk, key: Key) -> Action {
        let Some(l) = self.taskview_layout(desk) else { return Action::None };
        let n = desk.desktops;
        let Some(tv) = self.taskview.as_mut() else { return Action::None };
        let ids = desk.ids_on(tv.desk);
        let was_sending = tv.sending;
        let act = tv.key(key, n, &ids, l.cols, l.cols * l.shown_rows);
        let sending = tv.sending;
        let viewed = tv.desk;
        let mut action = Action::None;
        match act {
            taskview::Act::None => {}
            taskview::Act::Close => self.close_taskview(desk),
            taskview::Act::Go(d) => {
                self.close_taskview(desk);
                desk.switch_to(d);
            }
            // as the New tile does: no desktop-switch label from the Task View (layouts, section 8)
            taskview::Act::New => match desk.add_desktop(true) {
                Some(_) => self.close_taskview(desk),
                None => self.show_label(desk, format!("at most {} desktops", super::MAX_DESKTOPS)),
            },
            taskview::Act::Focus(id) => {
                self.close_taskview(desk);
                desk.focus(Some(id));
            }
            taskview::Act::CloseWindow(id) => action = Action::Close(id),
            taskview::Act::Remove(d) => {
                desk.remove_desktop(d);
                if let Some(tv) = &mut self.taskview {
                    tv.desk = if viewed == d {
                        d.saturating_sub(1)
                    } else if viewed > d {
                        viewed - 1
                    } else {
                        viewed
                    };
                    tv.tile = tv.desk;
                    tv.card = 0;
                    tv.first_row = 0;
                }
            }
            taskview::Act::Move(id, d) => {
                desk.move_window(id, d);
            }
            taskview::Act::NoDesktop(k) => self.show_label(desk, format!("no desktop {k}")),
        }
        if self.taskview.is_some() {
            // `D` waits for a number: say so
            if sending && !was_sending {
                let text = format!("Send to desktop: 1 to {}", desk.desktops);
                self.set_label(desk, Some(Label { text, until: u64::MAX }));
            } else if !sending && was_sending && matches!(self.label, Some(Label { until: u64::MAX, .. })) {
                self.clear_label(desk);
            }
            self.sync_taskview(desk);
        } else if self.label.as_ref().is_some_and(|l| l.until == u64::MAX) {
            self.clear_label(desk);
        }
        action
    }

    /// The pointer in the Task View: the close button, the wheel, dragging a card onto a tile.
    fn tv_pointer(&mut self, desk: &mut Desk, ui: Option<Hit>, event: mouse::Event, held: Option<Held>) {
        let (x, y) = (event.x as i32, event.y as i32);
        let threshold = desk.m.px(4);
        let press = self.press;
        let Some(tv) = self.taskview.as_mut() else { return };
        let before = (tv.over, tv.drag, tv.drop, tv.first_row);
        tv.over = match ui {
            Some(Hit::TvCard(i)) => Some(taskview::Over::Card(i)),
            Some(Hit::TvClose(i)) => Some(taskview::Over::Close(i)),
            _ => None,
        };
        if let mouse::Action::Wheel(d) = event.action {
            tv.first_row = if d > 0 { tv.first_row + 1 } else { tv.first_row.saturating_sub(1) };
        }
        if event.buttons & 1 != 0 {
            if let (Some(Held::Ui(Hit::TvCard(i))), mouse::Action::Move) = (held, event.action) {
                if tv.drag.is_none() && ((x - press.0).abs() >= threshold || (y - press.1).abs() >= threshold) {
                    // by id: windows may close, or the grid show another desktop, before the drop
                    tv.drag = desk.ids_on(tv.desk).get(i).copied();
                }
            }
            tv.drop = tv.drag.and(match ui {
                Some(Hit::TvTile(t)) => Some(t),
                _ => None,
            });
        } else if let Some(id) = tv.drag.take() {
            // let go: the window goes to the desktop under the pointer
            tv.drop = None;
            if let (true, Some(Hit::TvTile(t))) = (desk.get(id).is_some(), ui) {
                if t < desk.desktops {
                    desk.move_window(id, t);
                } else if let Some(d) = desk.add_desktop(false) {
                    desk.move_window(id, d);
                }
            }
            self.sync_taskview(desk);
            return;
        }
        if before != (tv.over, tv.drag, tv.drop, tv.first_row) {
            self.sync_taskview(desk);
        }
    }

    // --- Thumbnails (made by the manager, which has the cells) ---

    /// What a thumbnail shows around a window that does not fill the picture.
    pub fn thumb_background(&self) -> u32 {
        self.look.content.bg
    }

    /// Alt+Tab's thumbnails (the cards are drawn again).
    pub fn set_switcher_thumbs(&mut self, desk: &mut Desk, thumbs: Vec<(u32, Thumb)>) {
        self.switcher_thumbs = thumbs;
        let r = self.switcher_bounds(desk);
        desk.damage(r);
    }

    /// Where window `id`'s card shows its thumbnail in the open Task View (what a new thumbnail
    /// damages), if the card is on show.
    pub fn taskview_picture(&self, desk: &Desk, id: u32) -> Option<Rect> {
        let tv = self.taskview.as_ref()?;
        let i = desk.ids_on(tv.desk).iter().position(|&w| w == id)?;
        self.taskview_layout(desk)?.picture(i)
    }

    /// The cards on show in the Task View: window id and the picture size wanted.
    pub fn taskview_wanted(&self, desk: &Desk) -> Vec<(u32, (usize, usize))> {
        let (Some(tv), Some(l)) = (self.taskview.as_ref(), self.taskview_layout(desk)) else { return Vec::new() };
        let (pw, ph) = l.picture_size();
        desk.ids_on(tv.desk).into_iter().enumerate().filter(|&(i, _)| l.card(i).is_some()).map(|(_, id)| (id, (pw.max(1) as usize, ph.max(1) as usize))).collect()
    }
}

/// The wallpaper scaled to a tile (`size` pixels), or `None` if it cannot be made.
fn tile_wallpaper(p: &Prepared, size: (usize, usize), black: u32) -> Option<Thumb> {
    let view = gfx::View::new(&p.pixels, p.width, p.height, p.width)?;
    let mut px = crate::heap::try_vec(size.0.checked_mul(size.1)?, 0u32)?;
    gfx::ui::wallpaper::render(wallpaper::Mode::Fit, &view, size.0, size.1, black, &mut px).then_some(Thumb { w: size.0, h: size.1, px })
}

/// The clock's lines: the time (24h or 12h, with seconds if asked), then the date (dd/mm/yyyy)
/// unless `clock.date off`.
pub fn clock_lines(t: &theme::Theme, now: crate::rtc::DateTime) -> Vec<String> {
    let mut time = if t.clock_12h {
        let h = match now.hour % 12 {
            0 => 12,
            h => h,
        };
        format!("{h}:{:02}", now.minute)
    } else {
        format!("{:02}:{:02}", now.hour, now.minute)
    };
    if t.clock_seconds {
        time.push_str(&format!(":{:02}", now.second));
    }
    if t.clock_12h {
        time.push_str(if now.hour < 12 { " AM" } else { " PM" });
    }
    let mut lines = alloc::vec![time];
    if t.clock_date {
        lines.push(format!("{:02}/{:02}/{}", now.day, now.month, now.year));
    }
    lines
}

/// The question before leaving (`go`: "Leave", "Restart" or "Shut down") when the windows
/// titled `titles` (the most recently used first) have unsaved changes:
/// `notes.txt has unsaved changes. Leave anyway? (y/n)`, or with more of them
/// `notes.txt and 2 more have unsaved changes. Leave anyway? (y/n)`. A title too long for the
/// whole question to fit the dialog's three lines is cut with `...` (characters dropped from
/// its end until it fits).
pub fn unsaved_question(text: &UiText, s: Scale, titles: &[String], go: &str) -> String {
    let say = |name: &str| match titles.len() {
        0 | 1 => format!("{name} has unsaved changes. {go} anyway? (y/n)"),
        n => format!("{name} and {} more have unsaved changes. {go} anyway? (y/n)", n - 1),
    };
    let name = titles.first().map_or("", |t| t.as_str());
    let whole = say(name);
    if dialog::fits(text, s, whole.as_bytes()) {
        return whole;
    }
    for (end, _) in name.char_indices().rev() {
        let question = say(&format!("{}...", name[..end].trim_end()));
        if dialog::fits(text, s, question.as_bytes()) {
            return question;
        }
    }
    say("...")
}

/// An error opening something goes to the manager's screen (what a serial terminal shows).
fn report(result: Result<(), CmdError>) {
    if let Err(CmdError::Message(e)) = result {
        crate::println!("error: {e}");
    }
}
