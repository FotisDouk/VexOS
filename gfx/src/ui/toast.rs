//! Toasts (design section 8): a 280 x 56 u box near the tray that says a background job ended.
//! Up to three stack upward. Layout is pure; the kernel keeps the list and the time.

use super::art::Icon;
use super::{at, edges, shadow, Look, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// Size, distance from the screen's right edge and from the taskbar, gap between toasts (u).
pub const WIDTH: i32 = 280;
pub const HEIGHT: i32 = 56;
pub const MARGIN: i32 = 8;
pub const GAP: i32 = 8;
/// The most toasts shown at once.
pub const MAX: usize = 3;

/// What a toast says.
#[derive(Clone, Copy, Debug)]
pub struct Toast<'t> {
    /// The program's name (bold).
    pub title: &'t [u8],
    /// `finished (exit code 0)`, `exited with code 3`, `crashed: ...`.
    pub text: &'t [u8],
    pub icon: Icon,
    /// A non-zero exit or a crash: the bar is the close button's colour.
    pub error: bool,
}

/// Toast `i` (0 = the lowest): 8 u from the right edge of `work` (the screen above the
/// taskbar) and 8 u above its bottom, the next ones 8 u above that.
pub fn rect(work: Rect, s: Scale, i: usize) -> Rect {
    let (w, h, step) = (s.px(WIDTH) as i64, s.px(HEIGHT) as i64, s.px(HEIGHT + GAP) as i64);
    let x1 = work.right() - s.px(MARGIN) as i64;
    let y1 = work.bottom() - s.px(MARGIN) as i64 - step * i as i64;
    edges(x1 - w, y1 - h, x1, y1)
}

/// The rectangle all of `n` toasts and their shadows cover.
pub fn bounds(work: Rect, s: Scale, n: usize) -> Rect {
    if n == 0 {
        return Rect::new(0, 0, 0, 0);
    }
    let (low, high) = (rect(work, s, 0), rect(work, s, n - 1));
    let d = s.px(4);
    let all = low.union(&high);
    Rect::new(all.x, all.y, at(all.w, d), at(all.h, d))
}

/// The toast at (`x`, `y`) among `n`.
pub fn at_point(work: Rect, s: Scale, n: usize, x: i32, y: i32) -> Option<usize> {
    (0..n).find(|&i| rect(work, s, i).contains(x, y))
}

/// Draws one toast in `r` (from [`rect`]).
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, r: Rect, t: &Toast) {
    shadow(c, look, s, r);
    c.fill_rect(r, look.menu.bg);
    c.rect_outline(r, s.px(1), look.window_border);
    let bar = if t.error { look.button_close.bg } else { look.window_active.bg };
    let inner = super::inset(r, s.px(1));
    c.fill_rect(Rect::new(inner.x, inner.y, s.px(4), inner.h), bar);
    t.icon.draw(c, look, s, at(r.x, s.px(12)), at(r.y, s.px(8)), 1, false);
    let x = at(r.x, s.px(36));
    let room = (r.right() - s.px(MARGIN) as i64 - x as i64).clamp(0, i32::MAX as i64) as i32;
    text.draw_fit(c, Weight::Bold, x, at(r.y, s.px(10)), room, t.title, look.menu.fg);
    text.draw_fit(c, Weight::Regular, x, at(r.y, s.px(30)), room, t.text, look.menu_dim());
}
