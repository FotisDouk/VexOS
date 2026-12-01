//! The default wallpaper (design section 2): the `desktop` background, a dot every 16 u, and one
//! large flat V with a hard shadow at the lower right of the work area.

use super::{edges, Look, Scale};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// The dots' colour on a base: darker on a light enough base, else lighter.
pub fn dot_color(look: &Look, base: u32) -> u32 {
    // the design's "luminance >= 40 of 255": Rec. 709 luma of the channel values
    if luma(base) >= 40 {
        look.darken(base, 24)
    } else {
        look.lighten(base, 20)
    }
}

/// Rec. 709 luma of the gamma-encoded channels, 0..=255.
fn luma(c: u32) -> u32 {
    (2126 * ((c >> 16) & 0xFF) + 7152 * ((c >> 8) & 0xFF) + 722 * (c & 0xFF)) / 10_000
}

/// The V's rectangle in a work area (pixels): 44% of its height tall, 0.9 times that wide, its
/// lower edge 48 u above the work area's bottom and its right edge 64 u from the right.
pub fn v_rect(work: Rect, s: Scale) -> Rect {
    let h = work.h as i64 * 44 / 100;
    let w = h * 9 / 10;
    let x1 = work.right() - s.px(64) as i64;
    let y1 = work.bottom() - s.px(48) as i64;
    edges(x1 - w, y1 - h, x1, y1)
}

/// Draws the V filling `r`: two arms of width w/4 meeting in a flat bottom w/2 wide.
pub fn draw_v(c: &mut Canvas, r: Rect, rgb: u32) {
    let (w, h) = (r.w as i64, r.h as i64);
    if w <= 0 || h <= 0 {
        return;
    }
    let t = w / 4;
    let run = w / 2 - t;
    for y in 0..h {
        // the left arm at this row (sampled at the row's middle)
        let x0 = (2 * y + 1) * run / (2 * h);
        let x1 = x0 + t;
        let yy = r.y as i64 + y;
        c.fill_rect(edges(r.x as i64 + x0, yy, r.x as i64 + x1, yy + 1), rgb);
        c.fill_rect(edges(r.x as i64 + w - x1, yy, r.x as i64 + w - x0, yy + 1), rgb);
    }
}

/// Draws the whole default wallpaper over `work`.
pub fn draw(c: &mut Canvas, look: &Look, s: Scale, work: Rect) {
    let base = look.desktop.bg;
    c.fill_rect(work, base);
    let dot = dot_color(look, base);
    // a dot at (8 + 16 i, 8 + 16 j) u, its edges converted like every other box; only the dots
    // that can land on the canvas are visited
    let clip = work.intersect(&c.bounds());
    let per = 16 * s.percent() as i64;
    let range = |from: i64, len: i64| {
        let a = (from * 100 / per - 1).max(0);
        (a, a + len * 100 / per + 3)
    };
    let (i0, i1) = range(clip.x as i64 - work.x as i64, clip.w as i64);
    let (j0, j1) = range(clip.y as i64 - work.y as i64, clip.h as i64);
    for j in j0..j1 {
        for i in i0..i1 {
            let (x, y) = (work.x as i64 + s.px(8 + 16 * i as i32) as i64, work.y as i64 + s.px(8 + 16 * j as i32) as i64);
            let (x1, y1) = (work.x as i64 + s.px(10 + 16 * i as i32) as i64, work.y as i64 + s.px(10 + 16 * j as i32) as i64);
            c.fill_rect(edges(x, y, x1, y1).intersect(&clip), dot);
        }
    }
    let v = v_rect(work, s);
    let off = s.px(6);
    draw_v(c, v.translate(off, off), look.darken(base, 40));
    draw_v(c, v, look.lighten(base, 16));
}
