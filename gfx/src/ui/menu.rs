//! Popup menus (design 5.1, "Window menu"; the context menus of M2 use the same widget): 24 u
//! rows with the key letter underlined and a key hint right-aligned in the dimmed colour, 8 u
//! separators, a 2 u frame and a 4 u shadow. Layout, hit tests and key navigation are pure.

use super::{at, centre, edges, inset, shadow, Look, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// Row and separator heights, the frame, and the narrowest menu (u).
pub const ROW: i32 = 24;
pub const SEPARATOR: i32 = 8;
pub const FRAME: i32 = 2;
pub const MIN_WIDTH: i32 = 200;
/// The narrowest menu in the 8x16 fallback font.
pub const MIN_WIDTH_FALLBACK: i32 = 240;
/// Frame plus padding at the top and at the bottom (u).
const ENDS: i32 = 4;
/// Where a label starts, the room between label and hint, and the hint's right margin (u).
const TEXT_X: i32 = 28;
const HINT_GAP: i32 = 24;
const HINT_RIGHT: i32 = 12;

/// A row of a menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry<'t> {
    /// `key` is the letter that picks the row (underlined in the label, any case; 0 = none).
    Item { label: &'t [u8], key: u8, hint: &'t [u8], disabled: bool },
    Separator,
}

impl Entry<'_> {
    fn height(&self) -> i32 {
        match self {
            Entry::Item { .. } => ROW,
            Entry::Separator => SEPARATOR,
        }
    }

    fn pickable(&self) -> bool {
        matches!(self, Entry::Item { disabled: false, .. })
    }
}

/// The menu's size in pixels: 28 + widest label + 24 + widest hint + 12 u wide (at least
/// `MIN_WIDTH`, or `MIN_WIDTH_FALLBACK` in the 8x16 font), 8 u + its rows tall.
pub fn size(text: &UiText, s: Scale, entries: &[Entry]) -> (i32, i32) {
    let (mut label, mut hint) = (0, 0);
    for e in entries {
        if let Entry::Item { label: l, hint: h, .. } = e {
            label = label.max(text.width(Weight::Regular, l));
            hint = hint.max(text.width(Weight::Regular, h));
        }
    }
    let min = s.px(if text.has_ui_font() { MIN_WIDTH } else { MIN_WIDTH_FALLBACK });
    let w = (s.px(TEXT_X + HINT_GAP + HINT_RIGHT) as i64 + label as i64 + hint as i64).max(min as i64);
    let h: i32 = 2 * ENDS + entries.iter().map(Entry::height).sum::<i32>();
    (w.min(i32::MAX as i64) as i32, s.px(h))
}

/// A menu of size `w` x `h` with its top-left corner at the anchor, moved so that it stays on
/// `screen`: flipped left of `x` (or above `y`) when it would leave the screen there.
pub fn place(screen: Rect, x: i32, y: i32, w: i32, h: i32) -> Rect {
    let (x, y, w, h) = (x as i64, y as i64, w as i64, h as i64);
    let fit = |p: i64, len: i64, lo: i64, hi: i64| {
        let p = if p + len > hi { p - len } else { p };
        p.min(hi - len).max(lo)
    };
    let x = fit(x, w, screen.x as i64, screen.right());
    let y = fit(y, h, screen.y as i64, screen.bottom());
    edges(x, y, x + w, y + h)
}

/// Calls `f(index, row rectangle)` for every row.
fn each_row(menu: Rect, s: Scale, entries: &[Entry], mut f: impl FnMut(usize, Rect)) {
    let (x0, x1) = (menu.x as i64 + s.px(FRAME) as i64, menu.right() - s.px(FRAME) as i64);
    let mut u = ENDS;
    for (i, e) in entries.iter().enumerate() {
        let r = edges(x0, menu.y as i64 + s.px(u) as i64, x1, menu.y as i64 + s.px(u + e.height()) as i64);
        f(i, r);
        u += e.height();
    }
}

/// The pickable row under (`x`, `y`).
pub fn row_at(menu: Rect, s: Scale, entries: &[Entry], x: i32, y: i32) -> Option<usize> {
    let mut hit = None;
    each_row(menu, s, entries, |i, r| {
        if r.contains(x, y) && entries[i].pickable() {
            hit = Some(i);
        }
    });
    hit
}

/// The rectangle of row `i`.
pub fn row_rect(menu: Rect, s: Scale, entries: &[Entry], i: usize) -> Option<Rect> {
    let mut out = None;
    each_row(menu, s, entries, |k, r| {
        if k == i {
            out = Some(r);
        }
    });
    out
}

/// The pickable row whose key is `letter` (any case).
pub fn by_key(entries: &[Entry], letter: u8) -> Option<usize> {
    entries.iter().position(|e| match e {
        Entry::Item { key, disabled: false, .. } => *key != 0 && key.eq_ignore_ascii_case(&letter),
        _ => false,
    })
}

/// The row focused after Up (`down` false) or Down from `focused`: wraps, skips separators and
/// disabled rows. With nothing focused, Down takes the first row and Up the last.
pub fn step(entries: &[Entry], focused: Option<usize>, down: bool) -> Option<usize> {
    let n = entries.len();
    if n == 0 {
        return None;
    }
    let start = match focused {
        Some(f) => f % n,
        None if down => n - 1,
        None => 0,
    };
    (1..=n).map(|k| if down { (start + k) % n } else { (start + n - k % n) % n }).find(|&i| entries[i].pickable()).or(focused)
}

/// The first and last pickable rows (Home, End).
pub fn first(entries: &[Entry]) -> Option<usize> {
    entries.iter().position(Entry::pickable)
}

pub fn last(entries: &[Entry]) -> Option<usize> {
    entries.iter().rposition(Entry::pickable)
}

/// Fills `menu` with the menu face and draws its 2 u frame (1 u outline, 1 u light and dark
/// edges) and its shadow. Shared by every menu.
pub fn frame(c: &mut Canvas, look: &Look, s: Scale, menu: Rect) {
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
}

/// Draws the menu with `focused` highlighted.
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, menu: Rect, entries: &[Entry], focused: Option<usize>) {
    frame(c, look, s, menu);
    let face = look.menu.bg;
    each_row(menu, s, entries, |i, r| match entries[i] {
        Entry::Separator => {
            c.fill_rect(Rect::new(r.x, at(r.y, s.px(3)), r.w, s.px(1)), look.lo(face));
            c.fill_rect(Rect::new(r.x, at(r.y, s.px(4)), r.w, s.px(1)), look.hi(face));
        }
        Entry::Item { label, key, hint, disabled } => {
            let on = focused == Some(i) && !disabled;
            if on {
                c.fill_rect(r, look.menu_selected.bg);
            }
            let fg = if disabled {
                look.menu_dim()
            } else if on {
                look.menu_selected.fg
            } else {
                look.menu.fg
            };
            let top = centre(r.y, r.h, text.line());
            let x = at(menu.x, s.px(TEXT_X));
            let hint_w = text.width(Weight::Regular, hint);
            let hint_x = (menu.right() - s.px(HINT_RIGHT) as i64 - hint_w as i64) as i32;
            let room = (hint_x as i64 - x as i64 - if hint.is_empty() { 0 } else { s.px(8) as i64 }).max(0) as i32;
            let fit = text.fit(Weight::Regular, label, room);
            text.draw_fit(c, Weight::Regular, x, top, room, label, fg);
            if let Some(k) = label[..fit.len].iter().position(|b| key != 0 && b.eq_ignore_ascii_case(&key)) {
                let ux = x as i64 + text.width(Weight::Regular, &label[..k]) as i64;
                let uw = text.width(Weight::Regular, &label[k..k + 1]);
                let uy = text.baseline(top) as i64 + s.px(2) as i64;
                c.fill_rect(edges(ux, uy, ux + uw as i64, uy + s.px(1) as i64), fg);
            }
            if !hint.is_empty() {
                let hint_fg = if on { look.menu_selected.fg } else { look.menu_dim() };
                text.draw(c, Weight::Regular, hint_x, top, hint, hint_fg);
            }
        }
    });
}
