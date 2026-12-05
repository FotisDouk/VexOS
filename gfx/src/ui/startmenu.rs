//! The Start menu (design section 4): its rows, its rectangle above the taskbar, drawing, hit
//! tests, and the key navigation (up and down wrap over separators and disabled rows, Home, End,
//! a letter jumps to the next entry starting with it). All pure.

use super::art::Icon;
use super::{at, centre, edges, inset, shadow, Look, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// Row and separator heights, the menu's width and its frame (u).
pub const ROW: i32 = 28;
pub const SEPARATOR: i32 = 8;
pub const WIDTH: i32 = 320;
pub const FRAME: i32 = 2;
/// Frame plus padding at the top and at the bottom (u).
const ENDS: i32 = 4;
/// The scroll arrows' band when the menu is cut (u).
const ARROW_BAND: i32 = 16;

/// What stands before a row's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lead {
    Icon(Icon),
    /// A CP437 glyph of the 8x16 font, one 8 x 16 u cell centred in the icon's place (the power
    /// rows' arrows).
    Glyph(u8),
    None,
}

/// A row of the menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row<'t> {
    Item { lead: Lead, label: &'t [u8], flyout: bool, disabled: bool },
    Separator,
}

impl Row<'_> {
    fn height(&self) -> i32 {
        match self {
            Row::Item { .. } => ROW,
            Row::Separator => SEPARATOR,
        }
    }

    fn pickable(&self) -> bool {
        matches!(self, Row::Item { disabled: false, .. })
    }
}

/// The full height of a menu with these rows (u): 8 + 28 per row + 8 per separator.
pub fn full_height(rows: &[Row]) -> i32 {
    2 * ENDS + rows.iter().map(Row::height).sum::<i32>()
}

/// The menu's rectangle: anchored at the bottom-left of `work` (the screen above the taskbar),
/// as tall as its rows or `work`'s height - 8 u, whichever is less.
pub fn rect(work: Rect, s: Scale, rows: &[Row]) -> Rect {
    let h = (s.px(full_height(rows)) as i64).min(work.h as i64 - s.px(8) as i64).max(0);
    edges(work.x as i64, work.bottom() - h, work.x as i64 + s.px(WIDTH) as i64, work.bottom())
}

/// Where the rows go when the menu is `menu` and scrolled to `first`: the rows' area, and
/// whether arrows show above and below it.
fn area(menu: Rect, s: Scale, rows: &[Row], first: usize) -> (Rect, bool, bool) {
    let full = s.px(full_height(rows)) as i64;
    let inner = edges(menu.x as i64 + s.px(FRAME) as i64, menu.y as i64 + s.px(ENDS) as i64, menu.right() - s.px(FRAME) as i64, menu.bottom() - s.px(ENDS) as i64);
    if full <= menu.h as i64 {
        return (inner, false, false);
    }
    let up = first > 0;
    let band = s.px(ARROW_BAND) as i64;
    let top = inner.y as i64 + if up { band } else { 0 };
    // the rows below `first` that fit above a bottom band
    let bottom = inner.bottom() - band;
    let used: i64 = rows[first.min(rows.len())..].iter().map(|r| s.px(r.height()) as i64).sum();
    let down = top + used > inner.bottom();
    let y1 = if down { bottom } else { inner.bottom() };
    (edges(inner.x as i64, top, inner.right(), y1), up, down)
}

/// The rectangle of each visible row: calls `f(index, rect)` from `first` down while rows fit.
fn each_row(menu: Rect, s: Scale, rows: &[Row], first: usize, mut f: impl FnMut(usize, Rect)) {
    let (a, _, _) = area(menu, s, rows, first);
    let mut u = 0;
    for (i, row) in rows.iter().enumerate().skip(first) {
        let r = edges(a.x as i64, a.y as i64 + s.px(u) as i64, a.right(), a.y as i64 + s.px(u + row.height()) as i64);
        if r.bottom() > a.bottom() {
            break;
        }
        f(i, r);
        u += row.height();
    }
}

/// The row under the point `x`, `y`, if it is a pickable entry.
pub fn row_at(menu: Rect, s: Scale, rows: &[Row], first: usize, x: i32, y: i32) -> Option<usize> {
    let mut hit = None;
    each_row(menu, s, rows, first, |i, r| {
        if r.contains(x, y) && rows[i].pickable() {
            hit = Some(i);
        }
    });
    hit
}

/// The scroll position that shows row `i` (rows are scrolled one at a time).
pub fn first_showing(menu: Rect, s: Scale, rows: &[Row], first: usize, i: usize) -> usize {
    if i < first {
        return i;
    }
    let mut f = first;
    loop {
        let mut shown = false;
        each_row(menu, s, rows, f, |k, _| shown |= k == i);
        if shown || f >= i {
            return f;
        }
        f += 1;
    }
}

/// Draws the menu (with its shadow) scrolled to `first`, with `focused` highlighted.
#[allow(clippy::too_many_arguments)]
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, menu: Rect, rows: &[Row], first: usize, focused: Option<usize>) {
    shadow(c, look, s, menu);
    let face = look.menu.bg;
    c.fill_rect(menu, face);
    c.rect_outline(menu, s.px(1), look.window_border);
    let e = inset(menu, s.px(1));
    let t = s.px(1);
    c.fill_rect(Rect::new(e.x, e.y, e.w, t), look.hi(face));
    c.fill_rect(Rect::new(e.x, e.y, t, e.h), look.hi(face));
    c.fill_rect(edges(e.x as i64, e.bottom() - t as i64, e.right(), e.bottom()), look.lo(face));
    c.fill_rect(edges(e.right() - t as i64, e.y as i64, e.right(), e.bottom()), look.lo(face));

    each_row(menu, s, rows, first, |i, r| match rows[i] {
        Row::Separator => {
            c.fill_rect(Rect::new(r.x, at(r.y, s.px(3)), r.w, s.px(1)), look.lo(face));
            c.fill_rect(Rect::new(r.x, at(r.y, s.px(4)), r.w, s.px(1)), look.hi(face));
        }
        Row::Item { lead, label, flyout, disabled } => {
            let pair = if focused == Some(i) && !disabled { look.menu_selected } else { look.menu };
            if pair != look.menu {
                c.fill_rect(r, pair.bg);
            }
            let fg = if disabled { look.menu_dim() } else { pair.fg };
            let x = menu.x;
            let icon_y = centre(r.y, r.h, s.px(16));
            match lead {
                Lead::Icon(icon) => icon.draw(c, look, s, at(x, s.px(12)), icon_y, 1, false),
                Lead::Glyph(ch) => text.draw_cp437(c, ch, at(x, s.px(16)), centre(r.y, r.h, s.px(16)), s.px(8), s.px(16), fg),
                Lead::None => {}
            }
            let top = centre(r.y, r.h, text.line());
            let right = if flyout { menu.right() - s.px(24) as i64 } else { r.right() - s.px(8) as i64 };
            let max = (right - (at(x, s.px(40))) as i64).max(0) as i32;
            text.draw_fit(c, Weight::Regular, at(x, s.px(40)), top, max, label, fg);
            if flyout {
                text.draw_cp437(c, 0x10, (menu.right() - s.px(20) as i64) as i32, top, s.px(8), s.px(16), fg);
            }
        }
    });

    let (a, up, down) = area(menu, s, rows, first);
    let band = s.px(ARROW_BAND);
    let dim = look.menu_dim();
    let arrow_x = centre(a.x, a.w, s.px(8));
    if up {
        text.draw_cp437(c, 0x1E, arrow_x, at(a.y, -band), s.px(8), band, dim);
    }
    if down {
        text.draw_cp437(c, 0x1F, arrow_x, a.bottom() as i32, s.px(8), band, dim);
    }
}

/// A key for [`navigate`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nav {
    Up,
    Down,
    Home,
    End,
    /// A letter: the next entry after the focused one whose label starts with it (any case).
    Letter(u8),
}

/// The entry focused after `key`, from `focused` (`None` = nothing focused yet). Up and Down wrap
/// and skip separators and disabled rows; a letter with no match keeps the focus.
pub fn navigate(rows: &[Row], focused: Option<usize>, key: Nav) -> Option<usize> {
    let n = rows.len();
    let pickable = Pickable { rows };
    match key {
        Nav::Home => pickable.first(),
        Nav::End => pickable.last(),
        Nav::Down => match focused {
            None => pickable.first(),
            Some(f) => (1..=n).map(|k| (f + k) % n).find(|&i| rows[i].pickable()).or(focused),
        },
        Nav::Up => match focused {
            None => pickable.last(),
            Some(f) => (1..=n).map(|k| (f + n - k % n) % n).find(|&i| rows[i].pickable()).or(focused),
        },
        Nav::Letter(l) => {
            let start = focused.map_or(0, |f| f + 1);
            (0..n)
                .map(|k| (start + k) % n)
                .find(|&i| match rows[i] {
                    Row::Item { label, disabled: false, .. } => label.first().is_some_and(|c| c.eq_ignore_ascii_case(&l)),
                    _ => false,
                })
                .or(focused)
        }
    }
}

struct Pickable<'a, 't> {
    rows: &'a [Row<'t>],
}

impl Pickable<'_, '_> {
        pub fn first(&self) -> Option<usize> {
            self.rows.iter().position(|r| r.pickable())
        }

        pub fn last(&self) -> Option<usize> {
            self.rows.iter().rposition(|r| r.pickable())
        }
}

/// The Start menu's rows, as the design lists them.
pub const M1_ROWS: [Row<'static>; 15] = [
    Row::Item { lead: Lead::Icon(Icon::TERMINAL), label: b"Terminal", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::FILES), label: b"Files", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::EDITOR), label: b"Text Editor", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::PAINT), label: b"Paint", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::DEMO_3D), label: b"3D Demo", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::TASKS), label: b"Task Manager", flyout: false, disabled: false },
    Row::Separator,
    Row::Item { lead: Lead::Icon(Icon::FOLDER), label: b"Programs", flyout: true, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::FOLDER), label: b"Documents", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::FOLDER), label: b"Pictures", flyout: false, disabled: false },
    Row::Item { lead: Lead::Icon(Icon::TEXT), label: b"Manual", flyout: false, disabled: false },
    Row::Separator,
    Row::Item { lead: Lead::Glyph(0x1B), label: b"Leave desktop", flyout: false, disabled: false },
    Row::Item { lead: Lead::Glyph(0x18), label: b"Restart", flyout: false, disabled: false },
    Row::Item { lead: Lead::Glyph(0x19), label: b"Shut down", flyout: false, disabled: false },
];
