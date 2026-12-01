//! The desktop's look and its own controls: the wallpaper, the window chrome, the taskbar, the
//! Alt+Tab list and the y/n question. The compositor calls the `draw_*` hooks while it paints a
//! damaged rectangle (through a clipped `Target`, in screen pixels), and the manager asks `hit`
//! and `click` what the mouse touched and what that does.
//!
//! This is a plain first look so the core can run and be tested; the designed look (theme
//! items, the UI font, the Start menu, cards, snapping by drag) replaces it. The hooks' rules:
//! * `draw_window` paints every pixel of the frame's `outer` except `client` (the compositor
//!   draws the client and the room around whole cells), plus the shadow outside it, and nothing
//!   else: the frame's `bounds` is what gets redrawn when the window changes.
//! * `draw_top` paints what lies above every window (the taskbar unless a full-screen window
//!   is on top, the Alt+Tab list, the question); `hit` answers for exactly those parts.
//! * Anything that changes how these look calls `desk.damage(rect)` for the rectangle. Window
//!   changes (`Desk::changed`) come back through `windows_changed`.

use super::compose::Target;
use super::geom::{Frame, Metrics};
use super::{Command, Desk, Window};
use crate::theme::{self, Item};
use alloc::string::String;
use alloc::vec::Vec;
use gfx::Rect;

/// What the pointer is over in the desktop's own controls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// The taskbar, between its controls.
    Bar,
    Start,
    /// A window's taskbar button.
    Button(u32),
    /// The "show desktop" strip at the right end of the taskbar.
    ShowDesktop,
    Clock,
    /// The question's Yes or No button, or the rest of its box.
    Yes,
    No,
    Question,
    /// An entry of the Alt+Tab list.
    Switcher(usize),
}

/// What a click on the desktop's controls asks the manager to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    None,
    Command(Command),
    /// A taskbar button: focus the window, bring it back, or minimise it if it has the
    /// keyboard.
    Taskbar(u32),
    /// Close this window (a middle click on its taskbar button).
    Close(u32),
    /// The answer to the question.
    Answer(bool),
}

/// A y/n question in a box in the middle of the work area.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Question {
    pub text: String,
}

pub struct Ui {
    /// The clock as last drawn.
    clock: String,
    /// The question shown, if any (the manager owns its meaning).
    pub question: Option<Question>,
    /// While Alt+Tab is held: the list (window ids, most recent first) and the chosen entry.
    pub switcher: Option<(Vec<u32>, usize)>,
}

/// The theme's colors as RGB, from a VGA color byte (foreground, background).
fn colors(t: &Target, item: Item) -> (u32, u32) {
    t.p.colors(theme::attr(item))
}

const BUTTON_GLYPHS: [[&[u8]; 10]; 4] = [
    [b"..........", b"..........", b"..........", b"..........", b"..........", b"..........", b"..........", b"..........", b"xxxxxxxxxx", b".........."],
    [b"xxxxxxxxxx", b"xxxxxxxxxx", b"x........x", b"x........x", b"x........x", b"x........x", b"x........x", b"x........x", b"x........x", b"xxxxxxxxxx"],
    [b"..xxxxxxxx", b"..xxxxxxxx", b"..x......x", b"xxxxxxxx.x", b"xxxxxxxx.x", b"x......xxx", b"x......x..", b"x......x..", b"x......x..", b"xxxxxxxx.."],
    [b"x........x", b".x......x.", b"..x....x..", b"...x..x...", b"....xx....", b"....xx....", b"...x..x...", b"..x....x..", b".x......x.", b"x........x"],
];

impl Ui {
    pub fn new() -> Ui {
        Ui { clock: String::new(), question: None, switcher: None }
    }

    /// The taskbar.
    pub fn bar(m: &Metrics) -> Rect {
        let s = m.screen;
        Rect::new(s.x, s.y + s.h - m.taskbar, s.w, m.taskbar)
    }

    fn start_button(m: &Metrics) -> Rect {
        let bar = Self::bar(m);
        Rect::new(bar.x + m.px(4), bar.y + m.px(4), m.px(80), m.px(32))
    }

    fn show_desktop_strip(m: &Metrics) -> Rect {
        let bar = Self::bar(m);
        Rect::new(bar.x + bar.w - m.px(8), bar.y, m.px(8), bar.h)
    }

    fn clock_box(&self, m: &Metrics) -> Rect {
        let bar = Self::bar(m);
        let w = (self.clock.len() as i32 * m.cell.0 + m.px(16)).max(m.px(96));
        Rect::new(bar.x + bar.w - m.px(8) - m.px(8) - w, bar.y + m.px(4), w, m.px(32))
    }

    /// The windows' taskbar buttons, in the order they were opened.
    fn buttons(&self, desk: &Desk) -> Vec<(u32, Rect)> {
        let m = &desk.m;
        let mut ids: Vec<u32> = desk.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let bar = Self::bar(m);
        let x0 = bar.x + m.px(88);
        let end = self.clock_box(m).x - m.px(8);
        let gap = m.px(4);
        let n = ids.len() as i32;
        if n == 0 || end <= x0 {
            return Vec::new();
        }
        let width = ((end - x0 - gap * (n - 1)) / n).clamp(m.px(24), m.px(160));
        ids.iter()
            .enumerate()
            .map(|(i, &id)| (id, Rect::new(x0 + i as i32 * (width + gap), bar.y + m.px(4), width, m.px(32))))
            .filter(|(_, r)| r.x + r.w <= end)
            .collect()
    }

    fn question_box(m: &Metrics) -> Rect {
        let work = m.work();
        let (w, h) = (m.px(360), m.px(144));
        Rect::new(work.x + (work.w - w) / 2, work.y + (work.h - h) / 2, w, h)
    }

    fn answer_buttons(m: &Metrics) -> (Rect, Rect) {
        let b = Self::question_box(m);
        let (bw, bh) = (m.px(80), m.px(28));
        let y = b.y + b.h - m.px(16) - bh;
        let no = Rect::new(b.x + b.w - m.px(16) - bw, y, bw, bh);
        (no.translate(-(bw + m.px(8)), 0), no)
    }

    fn switcher_box(m: &Metrics, entries: usize) -> Rect {
        let work = m.work();
        let rows = entries.min(((work.h - m.px(48)) / m.cell.1).max(1) as usize) as i32;
        let (w, h) = (m.cell.0 * 44, m.cell.1 * (rows + 2));
        Rect::new(work.x + (work.w - w) / 2, work.y + (work.h - h) / 2, w, h)
    }

    // --- Hooks for the compositor ---

    pub fn draw_wallpaper(&self, t: &mut Target, desk: &Desk) {
        let (_, bg) = colors(t, Item::Desktop);
        t.fill(desk.m.screen, bg);
    }

    /// A raised 3D box: face, light edge top and left, dark edge bottom and right.
    fn raised(t: &mut Target, r: Rect, face: u32, sunken: bool) {
        let (light, dark) = (t.p.palette[15], t.p.palette[8]);
        let (top, bottom) = if sunken { (dark, light) } else { (light, dark) };
        t.fill(r, face);
        t.fill(Rect::new(r.x, r.y, r.w, 1), top);
        t.fill(Rect::new(r.x, r.y, 1, r.h), top);
        t.fill(Rect::new(r.x, r.y + r.h - 1, r.w, 1), bottom);
        t.fill(Rect::new(r.x + r.w - 1, r.y, 1, r.h), bottom);
    }

    pub fn draw_window(&self, t: &mut Target, desk: &Desk, win: &Window, f: &Frame) {
        let m = &desk.m;
        let o = f.outer;
        if f.normal {
            // The hard shadow, right and below.
            t.darken(Rect::new(o.x + o.w, o.y + m.shadow, m.shadow, o.h), 96);
            t.darken(Rect::new(o.x + m.shadow, o.y + o.h, o.w - m.shadow, m.shadow), 96);
        }
        let face = t.p.palette[7];
        if f.border > 0 {
            t.fill(o, face);
            t.outline(o, 1, t.p.palette[0]);
            let edge = Rect::new(o.x + 1, o.y + 1, o.w - 2, o.h - 2);
            t.outline(Rect::new(edge.x, edge.y, edge.w, 1), 1, t.p.palette[15]);
            t.outline(Rect::new(edge.x, edge.y, 1, edge.h), 1, t.p.palette[15]);
        }
        t.fill(f.line, t.p.palette[0]);
        if f.title.is_empty() {
            return;
        }
        let active = desk.focused == Some(win.id);
        let (fg, bg) = if active { colors(t, Item::SwitcherSelected) } else { (t.p.palette[7], t.p.palette[8]) };
        t.fill(f.title, bg);
        let icon = f.icon(m);
        t.fill(icon, fg);
        t.fill(Rect::new(icon.x + 2, icon.y + 2, icon.w - 4, icon.h - 4), bg);
        let [min, max, close] = f.buttons(m);
        let text_y = f.title.y + (f.title.h - m.cell.1) / 2;
        let room = (min.x - (icon.x + icon.w + m.px(8))) / m.cell.0;
        let title: Vec<u8> = win.title.bytes().take(room.max(0) as usize).collect();
        t.text(icon.x + icon.w + m.px(8), text_y, &title, fg, None);
        let dot = (m.scale / 100).clamp(1, 8) as i32;
        let maximised = win.place != super::geom::Placement::Normal;
        for (i, b) in [min, max, close].into_iter().enumerate() {
            let glyph = match i {
                0 => &BUTTON_GLYPHS[0],
                1 if maximised => &BUTTON_GLYPHS[2],
                1 => &BUTTON_GLYPHS[1],
                _ => &BUTTON_GLYPHS[3],
            };
            let (gx, gy) = (b.x + (b.w - 10 * dot) / 2, b.y + (b.h - 10 * dot) / 2);
            t.dots(gx, gy, glyph, dot, |c| (c == b'x').then_some(fg));
        }
    }

    pub fn draw_top(&self, t: &mut Target, desk: &Desk) {
        let m = &desk.m;
        if !desk.full_screen_on_top() {
            self.draw_bar(t, desk);
        }
        if let Some((list, at)) = &self.switcher {
            let (fg, bg) = colors(t, Item::Switcher);
            let (sfg, sbg) = colors(t, Item::SwitcherSelected);
            let b = Self::switcher_box(m, list.len());
            t.fill(b, bg);
            t.outline(b, m.px(2).max(1), fg);
            let rows = (b.h / m.cell.1 - 2).max(1) as usize;
            let first = at.saturating_sub(rows / 2).min(list.len().saturating_sub(rows));
            for (i, &id) in list.iter().enumerate().skip(first).take(rows) {
                let y = b.y + m.cell.1 * (1 + (i - first) as i32);
                let (f, g) = if i == *at { (sfg, sbg) } else { (fg, bg) };
                let row = Rect::new(b.x + m.cell.0, y, b.w - 2 * m.cell.0, m.cell.1);
                t.fill(row, g);
                let title = desk.get(id).map_or("", |w| w.title.as_str());
                let mark = if desk.get(id).is_some_and(|w| w.minimised) { " (minimised)" } else { "" };
                let text: Vec<u8> = alloc::format!(" {title}{mark}").bytes().take(42).collect();
                t.text(row.x, y, &text, f, None);
            }
        }
        if let Some(q) = &self.question {
            let (fg, bg) = colors(t, Item::Switcher);
            let b = Self::question_box(m);
            t.darken(Rect::new(b.x + m.shadow, b.y + b.h, b.w, m.shadow), 96);
            t.darken(Rect::new(b.x + b.w, b.y + m.shadow, m.shadow, b.h - m.shadow), 96);
            Self::raised(t, b, bg, false);
            t.outline(b, 1, t.p.palette[0]);
            t.text(b.x + m.px(16), b.y + m.px(24), q.text.as_bytes(), fg, None);
            let (yes, no) = Self::answer_buttons(m);
            for (r, label) in [(yes, &b"Yes"[..]), (no, &b"No"[..])] {
                Self::raised(t, r, bg, false);
                let x = r.x + (r.w - label.len() as i32 * m.cell.0) / 2;
                t.text(x, r.y + (r.h - m.cell.1) / 2, label, fg, None);
            }
        }
    }

    fn draw_bar(&self, t: &mut Target, desk: &Desk) {
        let m = &desk.m;
        let bar = Self::bar(m);
        if !bar.overlaps(&t.clip) {
            return;
        }
        let (fg, face) = colors(t, Item::Taskbar);
        t.fill(bar, face);
        t.fill(Rect::new(bar.x, bar.y, bar.w, 1), t.p.palette[15]);
        let start = Self::start_button(m);
        Self::raised(t, start, face, false);
        t.text(start.x + (start.w - 5 * m.cell.0) / 2, start.y + (start.h - m.cell.1) / 2, b"Start", fg, None);
        let (afg, abg) = colors(t, Item::TaskbarActive);
        for (id, r) in self.buttons(desk) {
            let Some(win) = desk.get(id) else { continue };
            let active = desk.focused == Some(id);
            let (f, g) = if active { (afg, abg) } else { (fg, face) };
            Self::raised(t, r, g, active);
            let room = ((r.w - m.px(16)) / m.cell.0).max(0) as usize;
            let mut title: Vec<u8> = win.title.bytes().collect();
            if win.minimised {
                title.insert(0, b'(');
                title.push(b')');
            }
            title.truncate(room);
            t.text(r.x + m.px(8), r.y + (r.h - m.cell.1) / 2, &title, f, None);
        }
        let (cfg, cbg) = colors(t, Item::TaskbarClock);
        let clock = self.clock_box(m);
        Self::raised(t, clock, cbg, true);
        let x = clock.x + (clock.w - self.clock.len() as i32 * m.cell.0) / 2;
        t.text(x, clock.y + (clock.h - m.cell.1) / 2, self.clock.as_bytes(), cfg, None);
        let strip = Self::show_desktop_strip(m);
        t.fill(Rect::new(strip.x, strip.y, 1, strip.h), t.p.palette[8]);
    }

    // --- Hooks for the manager ---

    /// The desktop's control at (`x`, `y`), if any: they lie above every window.
    pub fn hit(&self, desk: &Desk, x: i32, y: i32) -> Option<Hit> {
        let m = &desk.m;
        if self.question.is_some() {
            let (yes, no) = Self::answer_buttons(m);
            return Some(if yes.contains(x, y) {
                Hit::Yes
            } else if no.contains(x, y) {
                Hit::No
            } else {
                Hit::Question
            });
        }
        if let Some((list, at)) = &self.switcher {
            let b = Self::switcher_box(m, list.len());
            if b.contains(x, y) {
                let rows = (b.h / m.cell.1 - 2).max(1) as usize;
                let first = at.saturating_sub(rows / 2).min(list.len().saturating_sub(rows));
                let i = ((y - b.y) / m.cell.1 - 1).max(0) as usize + first;
                return Some(Hit::Switcher(i.min(list.len().saturating_sub(1))));
            }
        }
        let bar = Self::bar(m);
        if desk.full_screen_on_top() || !bar.contains(x, y) {
            return None;
        }
        if Self::start_button(m).contains(x, y) {
            return Some(Hit::Start);
        }
        if Self::show_desktop_strip(m).contains(x, y) {
            return Some(Hit::ShowDesktop);
        }
        if self.clock_box(m).contains(x, y) {
            return Some(Hit::Clock);
        }
        Some(self.buttons(desk).iter().find(|(_, r)| r.contains(x, y)).map_or(Hit::Bar, |&(id, _)| Hit::Button(id)))
    }

    /// A mouse button `button` (`mouse::Button`) was let go on `hit`, where it was also
    /// pressed.
    pub fn click(&mut self, _desk: &Desk, hit: Hit, button: crate::mouse::Button) -> Action {
        use crate::mouse::Button;
        match (hit, button) {
            (Hit::Start, Button::Left) => Action::Command(Command::StartMenu),
            (Hit::ShowDesktop, Button::Left) => Action::Command(Command::ShowDesktop),
            (Hit::Button(id), Button::Left) => Action::Taskbar(id),
            (Hit::Button(id), Button::Middle) => Action::Close(id),
            (Hit::Yes, Button::Left) => Action::Answer(true),
            (Hit::No, Button::Left) => Action::Answer(false),
            _ => Action::None,
        }
    }

    /// Called every step: the clock.
    pub fn tick(&mut self, desk: &mut Desk) {
        let clock = crate::desktop::clock_text(&theme::current(), crate::clock::now());
        let clock = String::from(clock.trim());
        if clock != self.clock {
            let old = self.clock_box(&desk.m);
            self.clock = clock;
            // The clock's width may change the taskbar's buttons too.
            desk.damage(Self::bar(&desk.m).union(&old));
        }
    }

    /// Asks a y/n question (it takes the keyboard until answered).
    pub fn ask(&mut self, desk: &mut Desk, text: String) {
        self.question = Some(Question { text });
        let b = Self::question_box(&desk.m);
        desk.damage(b.union(&b.translate(desk.m.shadow, desk.m.shadow)));
    }

    /// Takes the question away.
    pub fn unask(&mut self, desk: &mut Desk) {
        if self.question.take().is_some() {
            let b = Self::question_box(&desk.m);
            desk.damage(b.union(&b.translate(desk.m.shadow, desk.m.shadow)));
        }
    }

    /// Shows, moves or hides the Alt+Tab list.
    pub fn set_switcher(&mut self, desk: &mut Desk, switcher: Option<(Vec<u32>, usize)>) {
        let area = |s: &Option<(Vec<u32>, usize)>| s.as_ref().map_or(Rect::EMPTY, |(l, _)| Self::switcher_box(&desk.m, l.len()));
        desk.damage(area(&self.switcher).union(&area(&switcher)));
        self.switcher = switcher;
    }

    /// Windows came, went, or changed (order, focus, title, state): called by the compositor
    /// before a frame. Damages what shows them outside their frames (the taskbar).
    pub fn windows_changed(&self, desk: &mut Desk) {
        let bar = Self::bar(&desk.m);
        desk.damage(bar);
    }
}
