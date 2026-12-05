//! The taskbar (design section 3): Start, the Task View button (M3), one button per window
//! (shrinking to icon-only, then scrolling), the tray well with the clock, and the show-desktop
//! sliver. [`Layout`] is pure, so hit tests and the self-tests use the same rectangles as drawing.

use super::art::{self, Icon};
use super::{at, centre, bevel, edges, focus_ring, Edge, Look, Pair, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// The taskbar's height in u.
pub const HEIGHT: i32 = 40;
/// The narrowest and widest window button, and the gap between buttons (u).
pub const BUTTON_MIN: i32 = 20;
pub const BUTTON_MAX: i32 = 160;
pub const GAP: i32 = 4;
/// Below this width a window button shows only its icon (u).
pub const ICON_ONLY_BELOW: i32 = 64;

/// Where everything on the taskbar is, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub bar: Rect,
    pub start: Rect,
    pub task_view: Option<Rect>,
    /// The scroll arrows, when the buttons do not all fit.
    pub back: Option<Rect>,
    pub forward: Option<Rect>,
    /// The windows' buttons: `count` of them, `shown` visible from `first`, each `button_w` wide.
    pub count: usize,
    pub first: usize,
    pub shown: usize,
    pub button_w: i32,
    buttons_x: i32,
    gap: i32,
    content_y: i32,
    content_h: i32,
    pub well: Rect,
    /// The background jobs item in the tray (empty when the tray has none).
    pub jobs: Rect,
    pub clock: Rect,
    pub sliver: Rect,
}

impl Layout {
    /// The taskbar along the bottom of `screen`, for `count` window buttons, scrolled so that
    /// button `first` is the first shown (clamped). `clock_w` is the clock item's width in pixels
    /// (see [`clock_width`]); `task_view` adds the Task View button (M3).
    pub fn new(screen: Rect, s: Scale, count: usize, first: usize, task_view: bool, clock_w: i32) -> Layout {
        Layout::with_tray(screen, s, count, first, task_view, clock_w, 0)
    }

    /// [`Layout::new`] with the background jobs item (M4) in the tray, left of the clock:
    /// `jobs_w` pixels wide (see [`jobs_width`]), 0 for none.
    pub fn with_tray(screen: Rect, s: Scale, count: usize, first: usize, task_view: bool, clock_w: i32, jobs_w: i32) -> Layout {
        let p = |u: i32| s.px(u) as i64;
        let (x0, x1, y1) = (screen.x as i64, screen.right(), screen.bottom());
        let y0 = y1 - p(HEIGHT);
        let bar = edges(x0, y0, x1, y1);
        let (cy0, cy1) = (y0 + p(4), y0 + p(36));
        let start = edges(x0 + p(4), cy0, x0 + p(84), cy1);
        let task_view = task_view.then(|| edges(x0 + p(88), cy0, x0 + p(120), cy1));
        let sliver = edges(x1 - p(8), y0, x1, y1);
        let well_x1 = x1 - p(12);
        let jobs_w = jobs_w.max(0) as i64;
        let tray_w = clock_w.max(0) as i64 + p(16) + if jobs_w > 0 { jobs_w + p(8) } else { 0 };
        let well = edges(well_x1 - tray_w, cy0, well_x1, cy1);
        let jobs = if jobs_w > 0 { edges(well.x as i64 + p(8), cy0, well.x as i64 + p(8) + jobs_w, cy1) } else { Rect::new(0, 0, 0, 0) };
        let clock = edges(well_x1 - p(8) - clock_w.max(0) as i64, cy0, well_x1 - p(8), cy1);
        let strip_x0 = x0 + if task_view.is_some() { p(124) } else { p(88) };
        let strip_x1 = well.x as i64 - p(4);
        let (gap, min, max) = (p(GAP), p(BUTTON_MIN), p(BUTTON_MAX));
        let space = (strip_x1 - strip_x0).max(0);
        let n = count as i64;
        let mut l = Layout {
            bar,
            start,
            task_view,
            back: None,
            forward: None,
            count,
            first: 0,
            shown: count,
            button_w: 0,
            buttons_x: strip_x0 as i32,
            gap: gap as i32,
            content_y: cy0 as i32,
            content_h: (cy1 - cy0) as i32,
            well,
            jobs,
            clock,
            sliver,
        };
        if n == 0 {
            return l;
        }
        let w = (space - gap * (n - 1)) / n;
        if w >= min {
            l.button_w = w.min(max) as i32;
            return l;
        }
        // Scrolling: arrows of 16 u at both ends, 4 u from the buttons.
        let arrow = p(16);
        l.back = Some(edges(strip_x0, cy0, strip_x0 + arrow, cy1));
        l.forward = Some(edges(strip_x1 - arrow, cy0, strip_x1, cy1));
        let inner = (space - 2 * (arrow + gap)).max(0);
        let shown = ((inner + gap) / (min + gap)).max(1).min(n);
        l.shown = shown as usize;
        l.button_w = ((inner - gap * (shown - 1)) / shown).clamp(0, max) as i32;
        l.buttons_x = (strip_x0 + arrow + gap) as i32;
        l.first = first.min(count - l.shown);
        l
    }

    /// Whether the strip scrolls.
    pub fn scrolls(&self) -> bool {
        self.back.is_some()
    }

    /// The rectangle of window button `i`, or `None` if it is scrolled out of view.
    pub fn button(&self, i: usize) -> Option<Rect> {
        if i < self.first || i >= self.first + self.shown || i >= self.count {
            return None;
        }
        let k = (i - self.first) as i64;
        let x = self.buttons_x as i64 + k * (self.button_w as i64 + self.gap as i64);
        Some(edges(x, self.content_y as i64, x + self.button_w as i64, self.content_y as i64 + self.content_h as i64))
    }

    /// The scroll position that keeps button `i` in view, starting from this one.
    pub fn first_showing(&self, i: usize) -> usize {
        if i < self.first {
            i
        } else if i >= self.first + self.shown {
            i + 1 - self.shown
        } else {
            self.first
        }
    }
}

/// The clock item's width in pixels: at least 80 u (the date's width in the 8x16 font), or the
/// widest of its lines.
pub fn clock_width(text: &UiText, s: Scale, lines: &[&[u8]]) -> i32 {
    lines.iter().map(|l| text.width(Weight::Regular, l)).fold(s.px(80), i32::max)
}

/// The jobs item's width in pixels: the 12 u glyph, 4 u, and room for a two-digit count.
pub fn jobs_width(text: &UiText, s: Scale) -> i32 {
    s.px(16).saturating_add(text.width(Weight::Regular, b"00"))
}

/// A window button's state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Normal,
    /// The focused window's button.
    Active,
    Minimised,
}

/// One window's button.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'t> {
    pub title: &'t [u8],
    pub icon: Icon,
    pub state: State,
    pub hover: bool,
    pub pressed: bool,
}

/// What the taskbar shows.
#[derive(Clone, Copy, Debug)]
pub struct Bar<'t> {
    pub entries: &'t [Entry<'t>],
    pub start_open: bool,
    pub start_hover: bool,
    /// The keyboard focus is on the Start button.
    pub start_focus: bool,
    /// The clock: one line (time) or two (time over date).
    pub clock: &'t [&'t [u8]],
    /// The background jobs running, for the tray's jobs item (`None`: the layout has none).
    pub jobs: Option<usize>,
}

/// Draws the taskbar.
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, l: &Layout, b: &Bar) {
    let face = look.taskbar.bg;
    c.fill_rect(l.bar, face);
    c.fill_rect(Rect::new(l.bar.x, l.bar.y, l.bar.w, s.px(1)), look.hi(face));

    // Start
    let (start_face, start_edge) = if b.start_open {
        (look.pressed(face), Edge::Sunken)
    } else if b.start_hover {
        (look.hover(face), Edge::Raised)
    } else {
        (face, Edge::Raised)
    };
    bevel(c, look, s, l.start, start_face, Some(look.window_border), start_edge);
    let mark_y = centre(l.start.y, l.start.h, s.px(16));
    art::draw_glyph(c, look, s, &art::START_MARK, at(l.start.x, s.px(8)), mark_y, look.taskbar.fg);
    let text_top = centre(l.start.y, l.start.h, text.line());
    text.draw_fit(c, Weight::Bold, at(l.start.x, s.px(32)), text_top, s.px(40), b"Start", look.taskbar.fg);
    if b.start_focus {
        focus_ring(c, look, s, l.start);
    }

    if let Some(tv) = l.task_view {
        bevel(c, look, s, tv, face, Some(look.window_border), Edge::Raised);
        let (gx, gy) = art::centered(tv, s, 16, 16);
        art::draw_glyph(c, look, s, &art::TASK_VIEW, gx, gy, look.taskbar.fg);
    }

    for (i, e) in b.entries.iter().enumerate() {
        if let Some(r) = l.button(i) {
            draw_button(c, look, text, s, l, r, e);
        }
    }
    for (r, ch) in [(l.back, 0x11u8), (l.forward, 0x10u8)] {
        if let Some(r) = r {
            bevel(c, look, s, r, face, Some(look.window_border), Edge::Raised);
            text.draw_centered(c, Weight::Regular, r, &[ch], look.taskbar.fg);
        }
    }

    // the tray well and the clock
    let well = bevel(c, look, s, l.well, look.taskbar_clock.bg, None, Edge::Sunken);
    let _ = well;
    if let (Some(n), false) = (b.jobs, l.jobs.is_empty()) {
        let (gx, gy) = art::centered(Rect::new(l.jobs.x, l.jobs.y, s.px(12), l.jobs.h), s, 12, 12);
        art::draw_glyph(c, look, s, &art::TRAY_JOBS, gx, gy, look.taskbar_clock.fg);
        if n > 0 {
            let top = centre(l.jobs.y, l.jobs.h, text.line());
            let digits = alloc::format!("{n}");
            text.draw_fit(c, Weight::Regular, at(l.jobs.x, s.px(16)), top, l.jobs.w.saturating_sub(s.px(16)), digits.as_bytes(), look.taskbar_clock.fg);
        }
    }
    let lines = b.clock.len().min(2) as i32;
    let line = s.px(16);
    let top = centre(l.clock.y, l.clock.h, line.saturating_mul(lines));
    for (k, t) in b.clock.iter().take(2).enumerate() {
        let r = Rect::new(l.clock.x, at(top, line.saturating_mul(k as i32)), l.clock.w, line);
        text.draw_centered(c, Weight::Regular, r, t, look.taskbar_clock.fg);
    }

    // the show-desktop sliver: its first column is a dark line
    c.fill_rect(Rect::new(l.sliver.x, l.sliver.y, s.px(1), l.sliver.h), look.lo(face));
}

fn draw_button(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, l: &Layout, r: Rect, e: &Entry) {
    let face = look.taskbar.bg;
    let (fill, edge, fg) = match e.state {
        State::Active => (if e.pressed { look.pressed(look.taskbar_active.bg) } else { look.taskbar_active.bg }, Edge::Sunken, look.taskbar_active.fg),
        State::Normal | State::Minimised => {
            let fg = if e.state == State::Minimised { look.dim(look.taskbar) } else { look.taskbar.fg };
            if e.pressed {
                (look.pressed(face), Edge::Sunken, fg)
            } else if e.hover {
                (look.hover(face), Edge::Raised, fg)
            } else {
                (face, Edge::Raised, fg)
            }
        }
    };
    bevel(c, look, s, r, fill, Some(look.window_border), edge);
    let dim = e.state == State::Minimised;
    let icon_y = centre(r.y, r.h, s.px(16));
    if l.button_w < s.px(ICON_ONLY_BELOW) {
        e.icon.draw(c, look, s, centre(r.x, r.w, s.px(16)), icon_y, 1, dim);
    } else {
        e.icon.draw(c, look, s, at(r.x, s.px(8)), icon_y, 1, dim);
        let top = centre(r.y, r.h, text.line());
        text.draw_fit(c, Weight::Regular, at(r.x, s.px(32)), top, r.w.saturating_sub(s.px(40)), e.title, fg);
    }
    if e.state == State::Active {
        // the accent line on the taskbar face, under the button (taskbar y 36..38)
        let y = at(l.bar.y, s.px(36));
        c.fill_rect(edges(r.x as i64, y as i64, r.right(), (at(l.bar.y, s.px(38))) as i64), look.accent);
    }
}

/// The colours of the minimised title (for tests and the kernel's own checks).
pub fn minimised_title(look: &Look) -> u32 {
    look.dim(Pair::new(look.taskbar.fg, look.taskbar.bg))
}
