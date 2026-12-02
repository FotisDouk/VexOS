//! Icons on the wallpaper (design section 2): a grid of 96 x 96 u cells from (16, 16) u of the
//! work area, filled column by column; in each cell the 32 u icon (the 16 u art at 2x) and a
//! label of up to two lines of 88 u in the UI font. The chosen icon's label sits on a strip in
//! `desktop.selected`, and a 1 u `desktop.frame` box surrounds its cell; while the icons have the
//! keyboard the strip gets the focus ring.
//!
//! The wallpaper is black or a picture (D-019), so labels and the frame are judged against black:
//! a `desktop` colour under 4.5:1 there (the light preset's black text) becomes the palette's
//! white, and an unselected label has a 1 u hard shadow in black, which keeps it readable on a
//! bright picture and does not show on black.

use super::art::Icon;
use super::{at, centre, contrast, edges, focus_ring, Look, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// A cell's side, the first cell's offset from the work area's corner, a label line's width (u).
pub const CELL: i32 = 96;
pub const FIRST: i32 = 16;
pub const LABEL: i32 = 88;

/// How many columns and rows of cells fit in `work`.
pub fn grid(work: Rect, s: Scale) -> (usize, usize) {
    let cell = s.px(CELL).max(1) as i64;
    let fit = |len: i32| ((len as i64 - s.px(FIRST) as i64) / cell).max(0) as usize;
    (fit(work.w), fit(work.h))
}

/// Cell (`col`, `row`)'s rectangle.
pub fn cell(work: Rect, s: Scale, col: usize, row: usize) -> Rect {
    let (c, r) = (col.min(10_000) as i32, row.min(10_000) as i32);
    s.rect(work.x, work.y, FIRST + c * CELL, FIRST + r * CELL, CELL, CELL)
}

/// The cell under (`x`, `y`), if it is on the grid.
pub fn cell_at(work: Rect, s: Scale, x: i32, y: i32) -> Option<(usize, usize)> {
    let (cols, rows) = grid(work, s);
    let first = cell(work, s, 0, 0);
    if x < first.x || y < first.y {
        return None;
    }
    let cellpx = s.px(CELL).max(1) as i64;
    let (col, row) = (((x - first.x) as i64 / cellpx) as usize, ((y - first.y) as i64 / cellpx) as usize);
    // the edges are converted per cell: step back to the cell that really holds the point
    let (mut col, mut row) = (col, row);
    while col > 0 && x < cell(work, s, col, 0).x {
        col -= 1;
    }
    while row > 0 && y < cell(work, s, 0, row).y {
        row -= 1;
    }
    (col < cols && row < rows).then_some((col, row))
}

/// The label's two lines: where line 1 ends and where line 2 starts (line 2 runs to the end and
/// is cut with `...` when drawn). Line 1 breaks after the last space, `.`, `-` or `_` that fits,
/// else by width.
pub fn split_label(text: &UiText, s: Scale, label: &[u8]) -> (usize, usize) {
    let max = s.px(LABEL);
    if text.width(Weight::Regular, label) <= max {
        return (label.len(), label.len());
    }
    let mut n = 0;
    while n < label.len() && text.width(Weight::Regular, &label[..n + 1]) <= max {
        n += 1;
    }
    let brk = label[..n].iter().rposition(|b| matches!(b, b' ' | b'.' | b'-' | b'_')).filter(|&p| p > 0).map(|p| p + 1);
    let end = brk.unwrap_or(n.max(1));
    // a space at the break belongs to neither line
    let first_end = if label[end - 1] == b' ' { end - 1 } else { end };
    (first_end, end)
}

/// `rgb`, or the palette's white if `rgb` is under 4.5:1 on the palette's black.
fn on_black(look: &Look, rgb: u32) -> u32 {
    if contrast(rgb, look.black) >= 450 {
        rgb
    } else {
        look.white
    }
}

/// The colour of an unselected icon's label.
pub fn label_color(look: &Look) -> u32 {
    on_black(look, look.desktop.fg)
}

/// The colour of the chosen icon's 1 u frame.
pub fn frame_color(look: &Look) -> u32 {
    on_black(look, look.desktop_frame)
}

/// How an icon is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct State {
    pub selected: bool,
    /// The icons have the keyboard (the chosen one shows the focus ring).
    pub focused: bool,
    /// Lifted for a move: drawn darkened.
    pub lifted: bool,
}

/// Draws an icon and its label in cell `r`.
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, r: Rect, icon: Icon, label: &[u8], st: State) {
    let ix = centre(r.x, r.w, s.px(32));
    icon.draw(c, look, s, ix, at(r.y, s.px(8)), 2, false);
    if st.lifted {
        super::darken_rect(c, look, Rect::new(ix, at(r.y, s.px(8)), s.px(32), s.px(32)), 112);
    }
    let (end1, start2) = split_label(text, s, label);
    let lines: [&[u8]; 2] = [&label[..end1], &label[start2..]];
    let line = s.px(16);
    let max = s.px(LABEL);
    let (fg, strip) = if st.selected { (look.desktop_selected.fg, Some(look.desktop_selected.bg)) } else { (label_color(look), None) };
    let drop = s.px(1);
    let mut strips = Rect::EMPTY;
    for (k, l) in lines.iter().enumerate() {
        if l.is_empty() {
            continue;
        }
        let top = at(r.y, s.px(48 + 16 * k as i32));
        let fit = text.fit(Weight::Regular, l, max);
        let x = centre(r.x, r.w, fit.width);
        if let Some(bg) = strip {
            let band = edges(x as i64 - s.px(4) as i64, top as i64, x as i64 + fit.width as i64 + s.px(4) as i64, top as i64 + line as i64);
            c.fill_rect(band, bg);
            strips = if strips.is_empty() { band } else { strips.union(&band) };
        } else {
            text.draw_fit(c, Weight::Regular, at(x, drop), at(top, drop), max, l, look.black);
        }
        text.draw_fit(c, Weight::Regular, x, top, max, l, fg);
    }
    if st.selected {
        let inner = s.rect(r.x, r.y, 8, 8, CELL - 16, CELL - 16);
        c.rect_outline(inner, s.px(1), frame_color(look));
        if st.focused && !strips.is_empty() {
            let d = s.px(2) as i64;
            focus_ring(c, look, s, edges(strips.x as i64 - d, strips.y as i64 - d, strips.right() + d, strips.bottom() + d));
        }
    }
}
