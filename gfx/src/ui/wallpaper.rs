//! The wallpaper (design section 2): plain black (the palette's `black`), or a picture placed on
//! the screen by one of four modes. [`place`] is the placing maths; [`render`] makes the picture
//! at screen size once, so the desktop only copies rows from it afterwards.
//!
//! A picture that shrinks is area-averaged (each screen pixel averages the source pixels under
//! it); one that grows is interpolated between its four nearest pixels, so a small picture is
//! soft rather than blocky. Integer maths only, nothing panics, and the only allocation (a
//! column table of the screen's width, `COLUMN_BYTES` a column) is fallible.

use super::Look;
use crate::canvas::{Canvas, View};
use crate::rect::Rect;
use alloc::vec::Vec;

/// How a picture covers the screen (`theme wallpaper.mode`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Scaled to cover the whole screen, centred; what sticks out is cut off.
    Fill,
    /// Scaled to fit inside the screen, centred, with black bars.
    Fit,
    /// At its own size, centred (cut off if larger than the screen).
    Center,
    /// At its own size, repeated from the top-left corner.
    Tile,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Fill, Mode::Fit, Mode::Center, Mode::Tile];

    pub const fn name(self) -> &'static str {
        match self {
            Mode::Fill => "fill",
            Mode::Fit => "fit",
            Mode::Center => "center",
            Mode::Tile => "tile",
        }
    }

    /// The mode called `name` (any case; `centre` is accepted too).
    pub fn from_name(name: &str) -> Option<Mode> {
        if name.eq_ignore_ascii_case("centre") {
            return Some(Mode::Center);
        }
        Mode::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(name))
    }
}

/// What the desktop shows where there is no picture: the palette's black.
pub fn background(look: &Look) -> u32 {
    look.black
}

/// Fills `area` with the background (no picture).
pub fn draw(c: &mut Canvas, look: &Look, area: Rect) {
    c.fill_rect(area, background(look));
}

/// `a * b / c` rounded to the nearest, at least 1 (for sizes; `c` > 0).
fn muldiv(a: u32, b: u32, c: u32) -> i32 {
    let v = (a as u64 * b as u64 + c as u64 / 2) / c as u64;
    v.clamp(1, i32::MAX as u64) as i32
}

/// Where a `pw` x `ph` picture goes on a `sw` x `sh` screen: the rectangle it covers at the size
/// it is shown, in screen pixels (it may stick out on any side). For `Tile` it is the first
/// tile, at the top-left corner. Empty if the picture or the screen is.
///
/// `Fill` and `Fit` keep the picture's shape: the side that decides is the screen's, the other
/// is rounded to the nearest pixel. Centring rounds toward the top-left.
pub fn place(mode: Mode, pw: u32, ph: u32, sw: u32, sh: u32) -> Rect {
    if pw == 0 || ph == 0 || sw == 0 || sh == 0 {
        return Rect::EMPTY;
    }
    // the picture is wider than the screen for its height
    let wider = pw as u64 * sh as u64 >= ph as u64 * sw as u64;
    let (w, h) = match mode {
        Mode::Fill if wider => (muldiv(pw, sh, ph).max(sw as i32), sh as i32),
        Mode::Fill => (sw as i32, muldiv(ph, sw, pw).max(sh as i32)),
        Mode::Fit if wider => (sw as i32, muldiv(ph, sw, pw).min(sh as i32)),
        Mode::Fit => (muldiv(pw, sh, ph).min(sw as i32), sh as i32),
        Mode::Center | Mode::Tile => (pw.min(i32::MAX as u32) as i32, ph.min(i32::MAX as u32) as i32),
    };
    if mode == Mode::Tile {
        return Rect::new(0, 0, w, h);
    }
    let centre = |screen: u32, size: i32| (screen as i64 - size as i64).div_euclid(2) as i32;
    Rect::new(centre(sw, w), centre(sh, h), w, h)
}

/// One output column or row of a picture scaled from `src` to `dst` pixels: for shrinking, the
/// source range [a, b) it averages; for growing, the first source pixel and the weight (0..=256)
/// of the next one.
#[derive(Clone, Copy)]
struct Tap {
    a: u32,
    b: u32,
    weight: u32,
}

/// The bytes `render` allocates per screen column (its column table), for callers that check
/// the free memory first.
pub const COLUMN_BYTES: usize = core::mem::size_of::<Tap>();

fn tap(i: u64, src: u64, dst: u64, grow: bool) -> Tap {
    if grow {
        // the centre of output pixel i in source pixels, x 256, minus half a pixel
        let centre = ((2 * i + 1) * src * 256 / (2 * dst)) as i64 - 128;
        let max = (src as i64 - 1) * 256;
        let c = centre.clamp(0, max);
        let a = (c >> 8) as u32;
        Tap { a, b: (a + 1).min(src as u32 - 1), weight: (c & 0xFF) as u32 }
    } else {
        let a = (i * src / dst).min(src - 1);
        let b = ((i + 1) * src / dst).max(a + 1).min(src);
        Tap { a: a as u32, b: b as u32, weight: 0 }
    }
}

/// `x` (0..=256 of the way) between two pixels, per channel.
fn mix(p: u32, q: u32, w: u32) -> [u32; 3] {
    let ch = |s: u32| ((p >> s) & 0xFF) * (256 - w) + ((q >> s) & 0xFF) * w;
    [ch(16), ch(8), ch(0)]
}

/// Draws `src` at screen size into `out` (`sw` x `sh` pixels, row after row), placed by `mode`,
/// with `bg` where the picture does not reach. False (and `out` untouched) if `out` is too small
/// or the column tables cannot be allocated.
pub fn render(mode: Mode, src: &View, sw: usize, sh: usize, bg: u32, out: &mut [u32]) -> bool {
    let Some(len) = sw.checked_mul(sh) else { return false };
    if out.len() < len {
        return false;
    }
    let out = &mut out[..len];
    let (pw, ph) = (src.width(), src.height());
    if pw == 0 || ph == 0 || sw == 0 || sh == 0 {
        out.fill(bg);
        return true;
    }
    let row = |y: usize| src.row(y).unwrap_or(&[]);
    match mode {
        Mode::Tile => {
            for y in 0..sh {
                let s = row(y % ph);
                let line = &mut out[y * sw..(y + 1) * sw];
                for (x, o) in line.iter_mut().enumerate() {
                    *o = s.get(x % pw).copied().unwrap_or(bg);
                }
            }
            true
        }
        Mode::Center => {
            out.fill(bg);
            let r = place(mode, pw as u32, ph as u32, sw as u32, sh as u32);
            let mut c = match Canvas::new(out, sw, sh, sw) {
                Some(c) => c,
                None => return true,
            };
            c.blit(src, Rect::new(0, 0, pw as i32, ph as i32), r.x, r.y);
            true
        }
        Mode::Fill | Mode::Fit => {
            let r = place(mode, pw as u32, ph as u32, sw as u32, sh as u32);
            // the screen columns and rows the picture covers
            let (x0, x1) = (r.x.max(0) as usize, (r.right().min(sw as i64)).max(0) as usize);
            let (y0, y1) = (r.y.max(0) as usize, (r.bottom().min(sh as i64)).max(0) as usize);
            let grow = r.w as usize >= pw && r.h as usize >= ph;
            let mut cols: Vec<Tap> = Vec::new();
            if cols.try_reserve_exact(x1.saturating_sub(x0)).is_err() {
                return false;
            }
            for x in x0..x1 {
                cols.push(tap((x as i64 - r.x as i64) as u64, pw as u64, r.w as u64, grow));
            }
            out.fill(bg);
            for y in y0..y1 {
                let t = tap((y as i64 - r.y as i64) as u64, ph as u64, r.h as u64, grow);
                let line = &mut out[y * sw + x0..y * sw + x1];
                if grow {
                    let (top, bottom) = (row(t.a as usize), row(t.b as usize));
                    for (o, c) in line.iter_mut().zip(&cols) {
                        let px = |s: &[u32], x: u32| s.get(x as usize).copied().unwrap_or(bg);
                        let up = mix(px(top, c.a), px(top, c.b), c.weight);
                        let down = mix(px(bottom, c.a), px(bottom, c.b), c.weight);
                        let ch = |k: usize| (up[k] * (256 - t.weight) + down[k] * t.weight + 32768) >> 16;
                        *o = ch(0) << 16 | ch(1) << 8 | ch(2);
                    }
                } else {
                    for (o, c) in line.iter_mut().zip(&cols) {
                        let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
                        for sy in t.a..t.b {
                            let s = row(sy as usize);
                            for sx in c.a..c.b {
                                let p = s.get(sx as usize).copied().unwrap_or(bg);
                                r += ((p >> 16) & 0xFF) as u64;
                                g += ((p >> 8) & 0xFF) as u64;
                                b += (p & 0xFF) as u64;
                            }
                        }
                        let n = ((t.b - t.a) as u64 * (c.b - c.a) as u64).max(1);
                        let avg = |v: u64| ((v + n / 2) / n) as u32;
                        *o = avg(r) << 16 | avg(g) << 8 | avg(b);
                    }
                }
            }
            true
        }
    }
}
