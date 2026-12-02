//! The y/n question (design section 8): a 360 x 144 u window with only the close button, the
//! owner's name as its title, a `?` in the title bar's colour, the question wrapped in up to
//! three lines, and the `Yes` and `No` buttons at the bottom right. What is behind it is dimmed
//! by the caller (it covers the whole screen).

use super::art::Icon;
use super::window::{self, Button, Chrome, Frame};
use super::{at, bevel, centre, focus_ring, Edge, Look, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// The dialog's outer size, and the message's width (u).
pub const WIDTH: i32 = 360;
pub const HEIGHT: i32 = 144;
const TEXT_W: i32 = 272;
const LINES: usize = 3;

/// The parts of the dialog, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub outer: Rect,
    pub client: Rect,
    pub yes: Rect,
    pub no: Rect,
    /// The title bar's close button (= No).
    pub close: Rect,
}

/// A button's width: the text + 24 u, at least 80 u.
pub fn button_width(text: &UiText, s: Scale, label: &[u8], weight: Weight) -> i32 {
    (text.width(weight, label) as i64 + s.px(24) as i64).max(s.px(80) as i64).min(i32::MAX as i64) as i32
}

impl Layout {
    /// The dialog centred over `area`.
    pub fn new(area: Rect, s: Scale, text: &UiText) -> Layout {
        let (w, h) = (s.px(WIDTH), s.px(HEIGHT));
        let outer = Rect::new(centre(area.x, area.w, w), centre(area.y, area.h, h), w, h);
        let parts = window::parts(outer, s, Frame::Normal);
        let client = parts.client;
        let bh = s.px(28);
        let y = at(client.y, s.px(68));
        let no_w = button_width(text, s, b"No", Weight::Bold);
        let yes_w = button_width(text, s, b"Yes", Weight::Regular);
        let no_x = (client.right() - s.px(16) as i64 - no_w as i64) as i32;
        let no = Rect::new(no_x, y, no_w, bh);
        let yes = Rect::new(no_x.saturating_sub(s.px(8)).saturating_sub(yes_w), y, yes_w, bh);
        Layout { outer, client, yes, no, close: parts.close }
    }

    /// Everything it paints, its shadow included.
    pub fn bounds(&self, s: Scale) -> Rect {
        self.outer.union(&self.outer.translate(s.px(4), s.px(4)))
    }
}

/// Splits `msg` into at most three lines of at most `max` pixels: each line breaks after the
/// last space that fits (or by width), and the last line is cut with `...` by the drawing.
pub fn wrap(text: &UiText, msg: &[u8], max: i32) -> [(usize, usize); LINES] {
    let mut lines = [(0usize, 0usize); LINES];
    let mut start = 0;
    for (k, line) in lines.iter_mut().enumerate() {
        while start < msg.len() && msg[start] == b' ' {
            start += 1;
        }
        if start >= msg.len() {
            break;
        }
        let rest = &msg[start..];
        if k == LINES - 1 || text.width(Weight::Regular, rest) <= max {
            *line = (start, msg.len());
            break;
        }
        // the longest start that fits, then back to the last space in it (or just after it)
        let mut n = 0;
        while n < rest.len() && text.width(Weight::Regular, &rest[..n + 1]) <= max {
            n += 1;
        }
        let limit = n.min(rest.len() - 1);
        let end = rest[..=limit].iter().rposition(|&b| b == b' ').filter(|&p| p > 0).unwrap_or(n.max(1));
        *line = (start, start + end);
        start += end;
    }
    lines
}

/// Whether all of `msg` shows in the dialog's three lines (the last one is not cut).
pub fn fits(text: &UiText, s: Scale, msg: &[u8]) -> bool {
    let max = s.px(TEXT_W);
    wrap(text, msg, max).iter().all(|&(a, b)| text.width(Weight::Regular, &msg[a..b]) <= max)
}

/// Draws the dialog: `title` in the title bar, `msg` wrapped, and the focus on Yes or No.
#[allow(clippy::too_many_arguments)]
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, l: &Layout, title: &[u8], msg: &[u8], focus_yes: bool, close: Button) {
    super::shadow(c, look, s, l.outer);
    let chrome = Chrome {
        title,
        icon: Icon::TERMINAL,
        active: true,
        frame: Frame::Normal,
        buttons: [Button::Normal, Button::Normal, close],
        ring: false,
        close_only: true,
    };
    window::draw(c, look, text, s, l.outer, &chrome);
    let cl = l.client;
    c.fill_rect(cl, look.window.bg);
    // the ? at 2x, in the title bar's colour
    text.draw_cp437(c, b'?', at(cl.x, s.px(16)), at(cl.y, s.px(16)), s.px(16), s.px(32), look.window_active.bg);
    let max = s.px(TEXT_W);
    for (k, (a, b)) in wrap(text, msg, max).into_iter().enumerate() {
        if a < b {
            let top = at(cl.y, s.px(16 + 16 * k as i32));
            text.draw_fit(c, Weight::Regular, at(cl.x, s.px(64)), top, max, &msg[a..b], look.window.fg);
        }
    }
    for (r, label, default) in [(l.yes, &b"Yes"[..], false), (l.no, &b"No"[..], true)] {
        bevel(c, look, s, r, look.window.bg, Some(look.window_border), Edge::Raised);
        let weight = if default { Weight::Bold } else { Weight::Regular };
        text.draw_centered(c, weight, r, label, look.window.fg);
        if focus_yes != default {
            focus_ring(c, look, s, r);
        }
    }
}
