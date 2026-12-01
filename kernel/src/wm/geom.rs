//! Window geometry: the desktop's measures at a UI scale, where a window's parts are, what the
//! pointer is over, and the rules for moving and resizing. Pure, so the self-tests drive it.
//!
//! Measures are designed in "u" (1 u = 1 pixel at 100%; `CLAUDE/design` has the table) and
//! turned into pixels once, in `Metrics`. Rectangles are in screen pixels: (0, 0) is the top
//! left of the desktop's area.

use gfx::Rect;

/// Pixels of `u` units at `scale` percent, rounded (the display's cell size uses the same rule,
/// so 8 u is always exactly one cell wide).
pub const fn px(u: i32, scale: u32) -> i32 {
    (u * scale as i32 + 50) / 100
}

/// The smallest logical screen the windowed desktop runs on, in u.
pub const MIN_LOGICAL: (i32, i32) = (400, 300);

/// Every measure of the desktop at one UI scale, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Metrics {
    /// The UI scale in percent: the display's text scale.
    pub scale: u32,
    /// The whole desktop: (0, 0, width, height).
    pub screen: Rect,
    /// A text cell.
    pub cell: (i32, i32),
    /// Window frame on every side (4 u).
    pub frame: i32,
    /// The line on a snapped window's inner edge (1 u).
    pub line: i32,
    /// Title bar height (24 u).
    pub title: i32,
    /// A title-bar button (28 x 24 u).
    pub button: (i32, i32),
    /// The title-bar icon (16 u, 4 u from the bar's corner).
    pub icon: i32,
    /// Taskbar height (40 u).
    pub taskbar: i32,
    /// Hard shadow right and below a normal window (4 u).
    pub shadow: i32,
    /// How far the resize zone reaches outside a window (4 u).
    pub grab: i32,
    /// Corner resize squares (16 u).
    pub corner: i32,
    /// The smallest window (200 x 120 u).
    pub min: (i32, i32),
    /// How much of the title bar must stay inside the work area (64 u).
    pub keep: i32,
    /// Where cascaded windows start (48, 32 u from the work area's corner) and the step (32 u).
    pub cascade: (i32, i32, i32),
}

impl Metrics {
    pub fn new(width: i32, height: i32, scale: u32) -> Metrics {
        let p = |u| px(u, scale);
        Metrics {
            scale,
            screen: Rect::new(0, 0, width.max(1), height.max(1)),
            cell: (p(8).max(1), p(16).max(1)),
            frame: p(4),
            line: p(1),
            title: p(24),
            button: (p(28), p(24)),
            icon: p(16),
            taskbar: p(40),
            shadow: p(4),
            grab: p(4),
            corner: p(16),
            min: (p(200), p(120)),
            keep: p(64),
            cascade: (p(48), p(32), p(32)),
        }
    }

    pub fn px(&self, u: i32) -> i32 {
        px(u, self.scale)
    }

    /// The screen above the taskbar: where windows live.
    pub fn work(&self) -> Rect {
        let s = self.screen;
        Rect::new(s.x, s.y, s.w, (s.h - self.taskbar).max(1))
    }

    /// True if the screen is big enough at this scale (at least `MIN_LOGICAL`).
    pub fn big_enough(&self) -> bool {
        self.screen.w as i64 * 100 >= MIN_LOGICAL.0 as i64 * self.scale as i64
            && self.screen.h as i64 * 100 >= MIN_LOGICAL.1 as i64 * self.scale as i64
    }

    /// The outer size of a text window whose client is `cols` x `rows` cells.
    pub fn text_size(&self, (cols, rows): (usize, usize)) -> (i32, i32) {
        (2 * self.frame + cols as i32 * self.cell.0, 2 * self.frame + self.title + rows as i32 * self.cell.1)
    }

    /// The client grid of a normal text window of outer size `w` x `h` (whole cells that fit).
    pub fn text_grid(&self, w: i32, h: i32) -> (usize, usize) {
        let cols = (w - 2 * self.frame).max(0) / self.cell.0;
        let rows = (h - 2 * self.frame - self.title).max(0) / self.cell.1;
        (cols.max(1) as usize, rows.max(1) as usize)
    }
}

/// Where a window is: its own rectangle, or one the desktop gives it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    Normal,
    /// The whole work area (no frame; the title bar stays, the client right under it).
    Maximised,
    /// The left or right half of the work area: as maximised, plus a 1 u line on the inner
    /// edge, so two snapped windows never touch.
    Left,
    Right,
    /// The whole screen, taskbar included, with no title bar.
    FullScreen,
}

/// A window's parts, in screen pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Frame {
    pub outer: Rect,
    /// The title bar (empty in full screen).
    pub title: Rect,
    /// The room the client is cut from: inside the frame, below the title bar, inside a
    /// snapped window's line. The compositor paints the part the client leaves.
    pub inner: Rect,
    /// The client area: whole cells for text windows, at the top left of `inner`.
    pub client: Rect,
    /// A snapped window's 1 u line, full height on the edge that faces the rest of the
    /// screen (empty for every other placement); `ui.rs` paints it.
    pub line: Rect,
    /// The frame's width (0 when maximised, snapped or full screen).
    pub border: i32,
    /// A normal window: it has a shadow and can be resized by its edges.
    pub normal: bool,
}

impl Frame {
    /// The title-bar buttons: minimise, maximise (or restore), close.
    pub fn buttons(&self, m: &Metrics) -> [Rect; 3] {
        let (bw, bh) = m.button;
        let t = self.title;
        let close = Rect::new(t.x + t.w - bw, t.y, bw, bh.min(t.h));
        [close.translate(-2 * bw, 0), close.translate(-bw, 0), close]
    }

    /// The title-bar icon (also the window menu's button).
    pub fn icon(&self, m: &Metrics) -> Rect {
        let pad = (m.title - m.icon) / 2;
        Rect::new(self.title.x + pad, self.title.y + pad, m.icon, m.icon)
    }

    /// Everything the window paints, its shadow included: what to redraw when it changes.
    pub fn bounds(&self, m: &Metrics) -> Rect {
        if self.normal {
            self.outer.union(&self.outer.translate(m.shadow, m.shadow))
        } else {
            self.outer
        }
    }

    /// The client grid of a text window: (columns, rows).
    pub fn grid(&self, m: &Metrics) -> (usize, usize) {
        ((self.client.w / m.cell.0).max(1) as usize, (self.client.h / m.cell.1).max(1) as usize)
    }
}

/// The rectangle a placement other than `Normal` gives.
pub fn placed(m: &Metrics, place: Placement, normal: Rect) -> Rect {
    let work = m.work();
    let half = work.w / 2;
    match place {
        Placement::Normal => normal,
        Placement::Maximised => work,
        Placement::Left => Rect::new(work.x, work.y, half, work.h),
        Placement::Right => Rect::new(work.x + half, work.y, work.w - half, work.h),
        Placement::FullScreen => m.screen,
    }
}

/// A window's frame: `normal` is its own rectangle (used when `place` is `Normal`); `cells` for a
/// text window, whose client is cut to whole cells.
pub fn frame(m: &Metrics, place: Placement, normal: Rect, cells: bool) -> Frame {
    let outer = placed(m, place, normal);
    let (border, title_h) = match place {
        Placement::Normal => (m.frame, m.title),
        Placement::FullScreen => (0, 0),
        _ => (0, m.title),
    };
    // Inside the frame; a snapped window gives up its inner edge to the line.
    let mut side = Rect::new(outer.x + border, outer.y + border, (outer.w - 2 * border).max(0), (outer.h - 2 * border).max(0));
    let lw = m.line.min(side.w);
    let line = match place {
        Placement::Left => Rect::new(side.x + side.w - lw, side.y, lw, side.h),
        Placement::Right => Rect::new(side.x, side.y, lw, side.h),
        _ => Rect::EMPTY,
    };
    if !line.is_empty() {
        side.w -= lw;
        if place == Placement::Right {
            side.x += lw;
        }
    }
    let title = if title_h > 0 { Rect::new(side.x, side.y, side.w, title_h) } else { Rect::EMPTY };
    let inner = Rect::new(side.x, side.y + title_h, side.w, (side.h - title_h).max(0));
    let mut client = inner;
    if cells {
        client.w -= client.w % m.cell.0;
        client.h -= client.h % m.cell.1;
    }
    Frame { outer, title, inner, client, line, border, normal: place == Placement::Normal }
}

/// Edges of a resize, as bits.
pub const LEFT: u8 = 1;
pub const RIGHT: u8 = 2;
pub const TOP: u8 = 4;
pub const BOTTOM: u8 = 8;

/// What the pointer is over in a window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Client,
    Title,
    /// The title-bar icon (the window menu).
    Icon,
    Minimise,
    Maximise,
    Close,
    /// A resize zone: `LEFT | TOP` and so on.
    Edge(u8),
    /// The frame or the room around a text client that is not a resize zone.
    Border,
}

/// What the point (`x`, `y`) hits in a window with frame `f`, or `None` if it misses (the
/// resize zone of a normal window reaches `m.grab` outside it).
pub fn hit_frame(m: &Metrics, f: &Frame, x: i32, y: i32) -> Option<Part> {
    let o = f.outer;
    let zone = if f.normal { Rect::new(o.x - m.grab, o.y - m.grab, o.w + 2 * m.grab, o.h + 2 * m.grab) } else { o };
    if !zone.contains(x, y) {
        return None;
    }
    if f.normal {
        let b = f.border;
        let inner = Rect::new(o.x + b, o.y + b, o.w - 2 * b, o.h - 2 * b);
        if !inner.contains(x, y) {
            let (right, bottom) = (o.x + o.w, o.y + o.h);
            let mut edges = 0;
            if x < o.x + b {
                edges |= LEFT;
            }
            if x >= right - b {
                edges |= RIGHT;
            }
            if y < o.y + b {
                edges |= TOP;
            }
            if y >= bottom - b {
                edges |= BOTTOM;
            }
            // Near a corner, an edge zone resizes both ways.
            if edges & (LEFT | RIGHT) != 0 {
                if y < o.y + m.corner {
                    edges |= TOP;
                } else if y >= bottom - m.corner {
                    edges |= BOTTOM;
                }
            }
            if edges & (TOP | BOTTOM) != 0 {
                if x < o.x + m.corner {
                    edges |= LEFT;
                } else if x >= right - m.corner {
                    edges |= RIGHT;
                }
            }
            return Some(Part::Edge(edges));
        }
    }
    if f.title.contains(x, y) {
        let [min, max, close] = f.buttons(m);
        return Some(if close.contains(x, y) {
            Part::Close
        } else if max.contains(x, y) {
            Part::Maximise
        } else if min.contains(x, y) {
            Part::Minimise
        } else if f.icon(m).contains(x, y) {
            Part::Icon
        } else {
            Part::Title
        });
    }
    Some(if f.client.contains(x, y) { Part::Client } else { Part::Border })
}

/// Keeps a normal window reachable: at least `m.keep` of its title bar inside the work area
/// side to side, the title bar never above the work area and never below it.
pub fn clamp_move(m: &Metrics, r: Rect) -> Rect {
    let work = m.work();
    let (x_min, x_max) = (work.x + m.keep - (r.w - m.frame), work.x + work.w - m.keep - m.frame);
    let (y_min, y_max) = (work.y, work.y + work.h - m.frame - m.title);
    Rect::new(r.x.clamp(x_min.min(x_max), x_max.max(x_min)), r.y.clamp(y_min, y_max.max(y_min)), r.w, r.h)
}

/// Moves a normal window fully into the work area if it fits there (used when the screen
/// changes), and keeps it reachable either way (`clamp_move`).
pub fn fit_inside(m: &Metrics, r: Rect) -> Rect {
    let work = m.work();
    let x = r.x.min(work.x + work.w - r.w).max(work.x);
    let y = r.y.min(work.y + work.h - r.h).max(work.y);
    clamp_move(m, Rect::new(x, y, r.w, r.h))
}

/// A size limited to the minimum and the work area; for a text window cut to whole cells (and
/// then grown by one cell if that went below the minimum, when there is room).
pub fn fit_size(m: &Metrics, w: i32, h: i32, cells: bool) -> (i32, i32) {
    let work = m.work();
    let one = |v: i32, min: i32, max: i32, chrome: i32, cell: i32| -> i32 {
        let v = v.clamp(min.min(max), max);
        if !cells {
            return v;
        }
        let inner = (v - chrome).max(cell);
        let mut snapped = chrome + inner - inner % cell;
        if snapped < min && snapped + cell <= max {
            snapped += cell;
        }
        snapped
    };
    (
        one(w, m.min.0, work.w, 2 * m.frame, m.cell.0),
        one(h, m.min.1, work.h, 2 * m.frame + m.title, m.cell.1),
    )
}

/// A normal window's new rectangle while one of its edges (`edges`) is dragged by `dx`, `dy`
/// from `start`. The dragged edges stay inside the work area (unless they already were
/// outside), the opposite edges stay where they are, and the size follows `fit_size`.
pub fn resize(m: &Metrics, start: Rect, edges: u8, dx: i32, dy: i32, cells: bool) -> Rect {
    let work = m.work();
    let (mut x0, mut y0, mut x1, mut y1) = (start.x, start.y, start.x + start.w, start.y + start.h);
    if edges & LEFT != 0 {
        x0 = (x0 + dx).max(work.x.min(start.x));
    }
    if edges & RIGHT != 0 {
        x1 = (x1 + dx).min((work.x + work.w).max(start.x + start.w));
    }
    if edges & TOP != 0 {
        y0 = (y0 + dy).max(work.y.min(start.y));
    }
    if edges & BOTTOM != 0 {
        y1 = (y1 + dy).min((work.y + work.h).max(start.y + start.h));
    }
    let (w, h) = fit_size(m, x1 - x0, y1 - y0, cells);
    let x = if edges & LEFT != 0 { x1 - w } else { x0 };
    let y = if edges & TOP != 0 { y1 - h } else { y0 };
    Rect::new(x, y, w, h)
}

/// Where the `n`-th cascaded window of size `w` x `h` opens: 32 u further down and right each
/// time from (48, 32) u, starting again at the corner when it would leave the work area.
/// Returns the position and the next `n`.
pub fn cascade(m: &Metrics, n: i32, w: i32, h: i32) -> (i32, i32, i32) {
    let work = m.work();
    let (sx, sy, step) = m.cascade;
    let at = |n: i32| (work.x + sx + n * step, work.y + sy + n * step);
    let fits = |(x, y): (i32, i32)| x + w <= work.x + work.w && y + h <= work.y + work.h;
    let (n, pos) = if fits(at(n)) { (n, at(n)) } else { (0, at(0)) };
    if fits(pos) {
        return (pos.0, pos.1, n + 1);
    }
    // Too big to cascade: centered (it is never larger than the work area).
    (work.x + (work.w - w).max(0) / 2, work.y + (work.h - h).max(0) / 2, n + 1)
}

/// A rectangle scaled from one UI scale to another (positions and sizes), for a scale change.
pub fn rescale(r: Rect, from: u32, to: u32) -> Rect {
    if from == to || from == 0 {
        return r;
    }
    let s = |v: i32| (v as i64 * to as i64 / from as i64) as i32;
    Rect::new(s(r.x), s(r.y), s(r.w), s(r.h))
}
