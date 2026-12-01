//! Window chrome (design section 5.1): the frame, the title bar with its icon, title and the
//! `_` `[]` `X` buttons, the maximised and snapped forms, and the parts' rectangles for hit tests.

use super::art::{self, Icon};
use super::{bevel, edges, focus_ring, Edge, Look, Scale, UiText, Weight};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// How a window is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    /// Frame on every side.
    Normal,
    /// Fills the work area: no frame, the title bar with the client right under it.
    Maximised,
    /// The left or right half: as maximised, plus a 1 u line on the inner edge.
    SnappedLeft,
    SnappedRight,
}

/// A title-bar button's state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Button {
    #[default]
    Normal,
    Hover,
    Pressed,
}

/// The parts of a window, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Parts {
    pub outer: Rect,
    pub bar: Rect,
    pub icon: Rect,
    /// Where the title may be drawn (one line box).
    pub title: Rect,
    pub minimise: Rect,
    pub maximise: Rect,
    pub close: Rect,
    pub client: Rect,
}

/// Lays out a window whose outer rectangle is `outer`.
pub fn parts(outer: Rect, s: Scale, frame: Frame) -> Parts {
    let (x0, y0, x1, y1) = (outer.x as i64, outer.y as i64, outer.right(), outer.bottom());
    let p = |u: i32| s.px(u) as i64;
    let (bar, client) = match frame {
        Frame::Normal => (edges(x0 + p(4), y0 + p(4), x1 - p(4), y0 + p(28)), edges(x0 + p(4), y0 + p(28), x1 - p(4), y1 - p(4))),
        Frame::Maximised => (edges(x0, y0, x1, y0 + p(24)), edges(x0, y0 + p(24), x1, y1)),
        Frame::SnappedLeft => (edges(x0, y0, x1 - p(1), y0 + p(24)), edges(x0, y0 + p(24), x1 - p(1), y1)),
        Frame::SnappedRight => (edges(x0 + p(1), y0, x1, y0 + p(24)), edges(x0 + p(1), y0 + p(24), x1, y1)),
    };
    let (bx0, by0, bx1, by1) = (bar.x as i64, bar.y as i64, bar.right(), bar.bottom());
    let close = edges((bx1 - p(28)).max(bx0), by0, bx1, by1);
    let maximise = edges((bx1 - p(56)).max(bx0), by0, close.x as i64, by1);
    let minimise = edges((bx1 - p(84)).max(bx0), by0, maximise.x as i64, by1);
    let icon = edges(bx0 + p(4), by0 + p(4), bx0 + p(20), by0 + p(20));
    let title = edges(bx0 + p(28), by0 + p(4), (minimise.x as i64 - p(8)).max(bx0 + p(28)), by0 + p(20));
    Parts { outer, bar, icon, title, minimise, maximise, close, client }
}

/// What a window's chrome shows.
#[derive(Clone, Copy, Debug)]
pub struct Chrome<'t> {
    pub title: &'t [u8],
    pub icon: Icon,
    pub active: bool,
    pub frame: Frame,
    /// Minimise, maximise (or restore), close.
    pub buttons: [Button; 3],
    /// Move or size by keys: the focus ring at the frame's outer edge.
    pub ring: bool,
    /// Only the close button (dialogs, the Run box).
    pub close_only: bool,
}

/// Draws the chrome of a window (not its client area and not its shadow) and returns its parts.
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, outer: Rect, w: &Chrome) -> Parts {
    let parts = parts(outer, s, w.frame);
    let one = s.px(1);
    match w.frame {
        Frame::Normal => {
            let inner = bevel(c, look, s, outer, look.window.bg, Some(look.window_border), Edge::Raised);
            // the 2 u face is what `bevel` filled; nothing more to do for it
            let _ = inner;
        }
        Frame::Maximised | Frame::SnappedLeft | Frame::SnappedRight => {
            c.fill_rect(outer, look.window.bg);
            match w.frame {
                Frame::SnappedLeft => c.fill_rect(edges(outer.right() - one as i64, outer.y as i64, outer.right(), outer.bottom()), look.window_border),
                Frame::SnappedRight => c.fill_rect(Rect::new(outer.x, outer.y, one, outer.h), look.window_border),
                _ => {}
            }
        }
    }
    let bar = if w.active { look.window_active } else { look.window_inactive };
    c.fill_rect(parts.bar, bar.bg);
    w.icon.draw(c, look, s, parts.icon.x, parts.icon.y, 1, false);
    let title_end = if w.close_only { (parts.close.x as i64 - s.px(8) as i64).max(parts.title.x as i64) } else { parts.title.right() };
    let room = (title_end - parts.title.x as i64) as i32;
    text.draw_fit(c, Weight::Bold, parts.title.x, parts.title.y, room, w.title, bar.fg);
    let restore = w.frame != Frame::Normal;
    let glyphs: [&[&str]; 3] = [&art::MINIMISE, if restore { &art::RESTORE } else { &art::MAXIMISE }, &art::CLOSE];
    let rects = [parts.minimise, parts.maximise, parts.close];
    for i in if w.close_only { 2..3 } else { 0..3 } {
        let (face, fg) = match (i, w.buttons[i]) {
            (_, Button::Normal) => (None, bar.fg),
            (2, Button::Hover) => (Some(look.button_close.bg), look.button_close.fg),
            (2, Button::Pressed) => (Some(look.darken(look.button_close.bg, 40)), look.button_close.fg),
            (_, Button::Hover) => (Some(look.lighten(bar.bg, 40)), bar.fg),
            (_, Button::Pressed) => (Some(look.darken(bar.bg, 40)), bar.fg),
        };
        if let Some(f) = face {
            c.fill_rect(rects[i], f);
        }
        let (gx, gy) = art::centered(rects[i], s, 10, 10);
        art::draw_glyph(c, look, s, glyphs[i], gx, gy, fg);
    }
    if w.ring {
        focus_ring(c, look, s, outer);
    }
    parts
}

/// Where a dragged window will snap: a 4 u frame in the active title bar colour between two 1 u
/// outline lines, just inside `rect`, with nothing filled inside.
pub fn snap_preview(c: &mut Canvas, look: &Look, s: Scale, rect: Rect) {
    let one = s.px(1);
    c.rect_outline(rect, one, look.window_border);
    let mid = super::inset(rect, one);
    c.rect_outline(mid, s.px(4), look.window_active.bg);
    c.rect_outline(super::inset(mid, s.px(4)), one, look.window_border);
}

