//! Pixel buffers and the drawing operations on them.
//!
//! Pixels are `0x00RRGGBB`. Every operation clips to the canvas and works on any input without
//! panicking. Colour arguments keep their low 24 bits; blits copy source pixels verbatim.

use crate::rect::Rect;
use alloc::vec::Vec;

/// The largest width or height: coordinates are `i32`.
const MAX_SIDE: usize = i32::MAX as usize;

const RGB: u32 = 0x00FF_FFFF;

/// The slice length a `width` x `height` buffer with `pitch` needs (the last row needs no
/// padding), or `None` for an impossible shape.
fn needed_len(width: usize, height: usize, pitch: usize) -> Option<usize> {
    if width > MAX_SIDE || height > MAX_SIDE || pitch < width {
        return None;
    }
    if width == 0 || height == 0 {
        return Some(0);
    }
    (height - 1).checked_mul(pitch)?.checked_add(width)
}

/// Blends `src` over `dst` with `alpha` (0 = all `dst`, 255 = all `src`): per channel
/// `(src*a + dst*(255-a) + 127) / 255`. The result has a zero top byte.
pub fn blend(dst: u32, src: u32, alpha: u8) -> u32 {
    let a = alpha as u32;
    let ch = |shift: u32| {
        let s = (src >> shift) & 0xFF;
        let d = (dst >> shift) & 0xFF;
        ((s * a + d * (255 - a) + 127) / 255) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// The integer square root (the largest `r` with `r * r <= n`).
fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    // Start above the root, then Newton's method descends to it.
    let mut x = 1u64 << (64 - n.leading_zeros()).div_ceil(2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// The radius of a rounded corner that fits in a `w` x `h` rectangle.
fn clamp_radius(radius: i32, w: i64, h: i64) -> i64 {
    (radius.max(0) as i64).min(w / 2).min(h / 2)
}

/// The columns `[start, end)` that a rounded rectangle (outer edges `x0..x1`, `y0..y1`, corner
/// radius `r`, already clamped) covers on row `y`, or `None` if the row is outside it. Pixels count
/// when their centre is inside the corner circle.
fn rounded_span(x0: i64, y0: i64, x1: i64, y1: i64, r: i64, y: i64) -> Option<(i64, i64)> {
    if y < y0 || y >= y1 || x1 <= x0 {
        return None;
    }
    let j = (y - y0).min(y1 - 1 - y);
    if j >= r {
        return Some((x0, x1));
    }
    // Doubled coordinates keep the centres integral: the pixel (c, j) is inside the circle of
    // radius r around (r, r) when (2r-2c-1)^2 + (2r-2j-1)^2 <= 4r^2.
    let d = 2 * r - 2 * j - 1;
    let q = (4 * r * r - d * d) as u64;
    let s = isqrt(q) as i64;
    let inset = (2 * r - s) / 2;
    Some((x0 + inset, x1 - inset))
}

/// A read-only picture to copy from.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pixels: &'a [u32],
    width: usize,
    height: usize,
    pitch: usize,
}

impl<'a> View<'a> {
    /// `None` if `pitch < width`, a side is over `i32::MAX` or the slice is too short.
    pub fn new(pixels: &'a [u32], width: usize, height: usize, pitch: usize) -> Option<View<'a>> {
        if pixels.len() < needed_len(width, height, pitch)? {
            return None;
        }
        Some(View { pixels, width, height, pitch })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pitch(&self) -> usize {
        self.pitch
    }

    /// The pixel at `x`, `y`, or `None` outside the picture.
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return None;
        }
        self.pixels.get(y as usize * self.pitch + x as usize).copied()
    }

    /// Row `y` (`width` pixels), or `None` outside the picture.
    pub fn row(&self, y: usize) -> Option<&'a [u32]> {
        if y >= self.height {
            return None;
        }
        let start = y * self.pitch;
        self.pixels.get(start..start + self.width)
    }
}

/// A picture that owns its pixels (no padding: the pitch is the width).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    pixels: Vec<u32>,
    width: usize,
    height: usize,
}

impl Bitmap {
    /// A `width` x `height` bitmap filled with `fill`, or `None` if a side is over `i32::MAX`, the
    /// size overflows or the memory is not there. Never panics or aborts.
    pub fn try_new(width: usize, height: usize, fill: u32) -> Option<Bitmap> {
        if width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        let n = width.checked_mul(height)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(n).ok()?;
        pixels.resize(n, fill);
        Some(Bitmap { pixels, width, height })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.pixels
    }

    /// A canvas to draw on.
    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas { pixels: &mut self.pixels, width: self.width, height: self.height, pitch: self.width }
    }

    /// A source view for blits.
    pub fn view(&self) -> View<'_> {
        View { pixels: &self.pixels, width: self.width, height: self.height, pitch: self.width }
    }
}

/// A drawing surface over a borrowed pixel slice: `height` rows of `width` pixels, `pitch` pixels
/// apart. The `pitch - width` pixels of padding at the end of a row are never written.
#[derive(Debug)]
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    pitch: usize,
}

impl<'a> Canvas<'a> {
    /// `None` if `pitch < width`, a side is over `i32::MAX` or the slice is too short (it needs
    /// `(height - 1) * pitch + width` pixels).
    pub fn new(pixels: &'a mut [u32], width: usize, height: usize, pitch: usize) -> Option<Canvas<'a>> {
        if pixels.len() < needed_len(width, height, pitch)? {
            return None;
        }
        Some(Canvas { pixels, width, height, pitch })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pitch(&self) -> usize {
        self.pitch
    }

    /// The whole slice, padding included.
    pub fn pixels(&self) -> &[u32] {
        self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.pixels
    }

    /// The canvas as a read-only source.
    pub fn view(&self) -> View<'_> {
        View { pixels: self.pixels, width: self.width, height: self.height, pitch: self.pitch }
    }

    /// `0, 0, width, height`.
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    /// The pixel at `x`, `y`, or `None` outside.
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        self.view().pixel(x, y)
    }

    /// Sets one pixel (dropped outside).
    pub fn set_pixel(&mut self, x: i32, y: i32, rgb: u32) {
        self.put(x as i64, y as i64, rgb & RGB);
    }

    fn put(&mut self, x: i64, y: i64, rgb: u32) {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        if let Some(p) = self.pixels.get_mut(y as usize * self.pitch + x as usize) {
            *p = rgb;
        }
    }

    /// Clips edges (exclusive right and bottom) to the canvas; `None` if nothing is left.
    fn clip_edges(&self, x0: i64, y0: i64, x1: i64, y1: i64) -> Option<(usize, usize, usize, usize)> {
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (x1.min(self.width as i64), y1.min(self.height as i64));
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        Some((x0 as usize, y0 as usize, x1 as usize, y1 as usize))
    }

    /// The pixels `x0..x1` of row `y` (clipped), or `None`.
    fn row_slice(&mut self, y: usize, x0: usize, x1: usize) -> Option<&mut [u32]> {
        let start = y * self.pitch;
        self.pixels.get_mut(start + x0..start + x1)
    }

    /// Fills the columns `x0..x1` of row `y` (clipped).
    pub(crate) fn span(&mut self, y: i64, x0: i64, x1: i64, rgb: u32) {
        if let Some((x0, y, x1, _)) = self.clip_edges(x0, y, x1, y.saturating_add(1)) {
            if let Some(row) = self.row_slice(y, x0, x1) {
                row.fill(rgb);
            }
        }
    }

    fn fill_edges(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, rgb: u32) {
        if let Some((x0, y0, x1, y1)) = self.clip_edges(x0, y0, x1, y1) {
            for y in y0..y1 {
                if let Some(row) = self.row_slice(y, x0, x1) {
                    row.fill(rgb);
                }
            }
        }
    }

    /// Fills a rectangle.
    pub fn fill_rect(&mut self, rect: Rect, rgb: u32) {
        if !rect.is_empty() {
            self.fill_edges(rect.x as i64, rect.y as i64, rect.right(), rect.bottom(), rgb & RGB);
        }
    }

    /// Blends `rgb` over a rectangle with `alpha` (see [`blend`]); 255 is a plain fill.
    pub fn blend_rect(&mut self, rect: Rect, rgb: u32, alpha: u8) {
        if rect.is_empty() {
            return;
        }
        let rgb = rgb & RGB;
        if alpha == 255 {
            return self.fill_rect(rect, rgb);
        }
        if let Some((x0, y0, x1, y1)) = self.clip_edges(rect.x as i64, rect.y as i64, rect.right(), rect.bottom()) {
            for y in y0..y1 {
                if let Some(row) = self.row_slice(y, x0, x1) {
                    for p in row {
                        *p = blend(*p, rgb, alpha);
                    }
                }
            }
        }
    }

    /// A horizontal line of `len` pixels from `x`, `y` to the right.
    pub fn hline(&mut self, x: i32, y: i32, len: i32, rgb: u32) {
        self.fill_rect(Rect::new(x, y, len, 1), rgb);
    }

    /// A vertical line of `len` pixels from `x`, `y` down.
    pub fn vline(&mut self, x: i32, y: i32, len: i32, rgb: u32) {
        self.fill_rect(Rect::new(x, y, 1, len), rgb);
    }

    /// A line from `x0`, `y0` to `x1`, `y1`, both end pixels included (Bresenham).
    ///
    /// The line is `line(a, b) == line(b, a)`: it is always walked from the end with the smaller
    /// coordinate along its longer axis. With `n` steps along that axis and `k` along the other
    /// (`k <= n`), step `i` is `floor((2*k*i + n) / (2*n))` pixels off the start along the short
    /// axis, so exact halves round toward the later pixel. The segment is clipped with integer
    /// maths first (the range of steps that land on the canvas is computed in closed form), so a
    /// line with huge coordinates costs at most the canvas size.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, rgb: u32) {
        let rgb = rgb & RGB;
        let (mut x0, mut y0, mut x1, mut y1) = (x0 as i64, y0 as i64, x1 as i64, y1 as i64);
        let x_major = (x1 - x0).abs() >= (y1 - y0).abs();
        // Walk toward increasing coordinate on the long axis.
        if (x_major && x1 < x0) || (!x_major && y1 < y0) {
            core::mem::swap(&mut x0, &mut x1);
            core::mem::swap(&mut y0, &mut y1);
        }
        let (n, k) = if x_major { (x1 - x0, (y1 - y0).abs()) } else { (y1 - y0, (x1 - x0).abs()) };
        if n == 0 {
            return self.put(x0, y0, rgb);
        }
        // a: the long axis, b: the short axis; bs: which way b goes.
        let (a0, b0, a_len, b_len, bs) = if x_major {
            (x0, y0, self.width as i64, self.height as i64, if y1 >= y0 { 1 } else { -1 })
        } else {
            (y0, x0, self.height as i64, self.width as i64, if x1 >= x0 { 1 } else { -1 })
        };
        // The steps i in 0..=n whose long-axis coordinate a0 + i is on the canvas.
        let mut lo = (-a0).max(0);
        let mut hi = (a_len - 1 - a0).min(n);
        // The short-axis offsets m in 0..=k whose coordinate b0 + bs*m is on the canvas.
        let (mut m_lo, mut m_hi) = if bs > 0 { (-b0, b_len - 1 - b0) } else { (b0 - (b_len - 1), b0) };
        m_lo = m_lo.max(0);
        m_hi = m_hi.min(k);
        if lo > hi || m_lo > m_hi {
            return;
        }
        if k > 0 {
            // offset(i) >= m_lo  <=>  i >= ceil((2n*m_lo - n) / 2k)
            // offset(i) <= m_hi  <=>  i <  ceil((2n*(m_hi+1) - n) / 2k)
            let (n128, k128) = (n as i128, k as i128);
            let ceil = |num: i128| ((num + 2 * k128 - 1) / (2 * k128)) as i64;
            if m_lo > 0 {
                lo = lo.max(ceil(2 * n128 * m_lo as i128 - n128));
            }
            if m_hi < k {
                hi = hi.min(ceil(2 * n128 * (m_hi as i128 + 1) - n128) - 1);
            }
            if lo > hi {
                return;
            }
        }
        // Offset and remainder at the first step: 2k*lo + n = 2n*m + e with 0 <= e < 2n.
        let start = 2 * k as i128 * lo as i128 + n as i128;
        let mut m = (start / (2 * n as i128)) as i64;
        let mut e = (start % (2 * n as i128)) as i64;
        for i in lo..=hi {
            let (a, b) = (a0 + i, b0 + bs * m);
            if x_major {
                self.put(a, b, rgb);
            } else {
                self.put(b, a, rgb);
            }
            e += 2 * k;
            if e >= 2 * n {
                e -= 2 * n;
                m += 1;
            }
        }
    }

    /// The outline of a rectangle, `thickness` pixels wide, inside the rectangle. If it is thicker
    /// than half the rectangle, the whole rectangle is filled.
    pub fn rect_outline(&mut self, rect: Rect, thickness: i32, rgb: u32) {
        if rect.is_empty() || thickness <= 0 {
            return;
        }
        let rgb = rgb & RGB;
        let t = thickness as i64;
        let (x0, y0, x1, y1) = (rect.x as i64, rect.y as i64, rect.right(), rect.bottom());
        if 2 * t >= x1 - x0 || 2 * t >= y1 - y0 {
            return self.fill_edges(x0, y0, x1, y1, rgb);
        }
        self.fill_edges(x0, y0, x1, y0 + t, rgb);
        self.fill_edges(x0, y1 - t, x1, y1, rgb);
        self.fill_edges(x0, y0 + t, x0 + t, y1 - t, rgb);
        self.fill_edges(x1 - t, y0 + t, x1, y1 - t, rgb);
    }

    /// A filled rectangle with rounded corners. A pixel belongs to a corner when its centre is
    /// inside the quarter circle of `radius` (limited to half the width and height); radius 0 and
    /// 1 give a plain rectangle.
    pub fn rounded_rect(&mut self, rect: Rect, radius: i32, rgb: u32) {
        if rect.is_empty() {
            return;
        }
        let rgb = rgb & RGB;
        let (x0, y0, x1, y1) = (rect.x as i64, rect.y as i64, rect.right(), rect.bottom());
        let r = clamp_radius(radius, x1 - x0, y1 - y0);
        let Some((_, ya, _, yb)) = self.clip_edges(x0, y0, x1, y1) else { return };
        for y in ya as i64..yb as i64 {
            if let Some((a, b)) = rounded_span(x0, y0, x1, y1, r, y) {
                self.span(y, a, b, rgb);
            }
        }
    }

    /// The outline of a rounded rectangle, `thickness` wide, inside the rectangle: the shape of
    /// [`Canvas::rounded_rect`] minus the same shape shrunk by `thickness` with the radius reduced
    /// by `thickness`.
    pub fn rounded_rect_outline(&mut self, rect: Rect, radius: i32, thickness: i32, rgb: u32) {
        if rect.is_empty() || thickness <= 0 {
            return;
        }
        let rgb = rgb & RGB;
        let t = thickness as i64;
        let (x0, y0, x1, y1) = (rect.x as i64, rect.y as i64, rect.right(), rect.bottom());
        let r = clamp_radius(radius, x1 - x0, y1 - y0);
        let inner = !(2 * t >= x1 - x0 || 2 * t >= y1 - y0);
        let (ix0, iy0, ix1, iy1) = (x0 + t, y0 + t, x1 - t, y1 - t);
        let ir = clamp_radius((r - t).max(0) as i32, ix1 - ix0, iy1 - iy0);
        let Some((_, ya, _, yb)) = self.clip_edges(x0, y0, x1, y1) else { return };
        for y in ya as i64..yb as i64 {
            let Some((a, b)) = rounded_span(x0, y0, x1, y1, r, y) else { continue };
            let hole = if inner { rounded_span(ix0, iy0, ix1, iy1, ir, y) } else { None };
            match hole {
                Some((c, d)) => {
                    self.span(y, a, c, rgb);
                    self.span(y, d, b, rgb);
                }
                None => self.span(y, a, b, rgb),
            }
        }
    }

    /// Copies the `src_rect` part of `src` to `dx`, `dy`. Parts of `src_rect` outside the source
    /// and parts landing outside the canvas are cut off; whole rows are copied with
    /// `copy_from_slice`, with no per-pixel work.
    pub fn blit(&mut self, src: &View, src_rect: Rect, dx: i32, dy: i32) {
        if src_rect.is_empty() {
            return;
        }
        let (mut sx0, mut sy0) = (src_rect.x as i64, src_rect.y as i64);
        let (mut sx1, mut sy1) = (src_rect.right().min(src.width as i64), src_rect.bottom().min(src.height as i64));
        let (mut tx, mut ty) = (dx as i64, dy as i64);
        // Cut the source to the picture (the destination shifts with it), then the destination to
        // the canvas (the source shifts with it).
        if sx0 < 0 {
            tx -= sx0;
            sx0 = 0;
        }
        if sy0 < 0 {
            ty -= sy0;
            sy0 = 0;
        }
        if tx < 0 {
            sx0 -= tx;
            tx = 0;
        }
        if ty < 0 {
            sy0 -= ty;
            ty = 0;
        }
        sx1 = sx1.min(sx0 + (self.width as i64 - tx));
        sy1 = sy1.min(sy0 + (self.height as i64 - ty));
        if sx0 >= sx1 || sy0 >= sy1 {
            return;
        }
        let (w, h) = ((sx1 - sx0) as usize, (sy1 - sy0) as usize);
        let (sx, sy, tx, ty) = (sx0 as usize, sy0 as usize, tx as usize, ty as usize);
        for row in 0..h {
            let from = (sy + row) * src.pitch + sx;
            let to = (ty + row) * self.pitch + tx;
            if let (Some(s), Some(d)) = (src.pixels.get(from..from + w), self.pixels.get_mut(to..to + w)) {
                d.copy_from_slice(s);
            }
        }
    }

    /// Copies `src_rect` of `src`, stretched or shrunk to `dst_rect`, with nearest-neighbour
    /// sampling and the pixel-centre rule: destination column `i` takes the source column
    /// `src_rect.x + ((2*i + 1) * src_rect.w) / (2 * dst_rect.w)` (rows the same). Source pixels
    /// outside the picture are skipped (the destination keeps its pixel); the destination is
    /// clipped to the canvas. Equal sizes give exactly [`Canvas::blit`].
    ///
    /// The column map is built once per call; if that allocation fails, each pixel computes its
    /// own column instead (same picture, slower).
    pub fn blit_scaled(&mut self, src: &View, src_rect: Rect, dst_rect: Rect) {
        self.blit_scaled_impl(src, src_rect, dst_rect, true);
    }

    /// The fallback path of [`Canvas::blit_scaled`] (no column map, no equal-size shortcut), for
    /// the tests.
    #[cfg(test)]
    pub(crate) fn blit_scaled_without_map(&mut self, src: &View, src_rect: Rect, dst_rect: Rect) {
        self.blit_scaled_impl(src, src_rect, dst_rect, false);
    }

    fn blit_scaled_impl(&mut self, src: &View, src_rect: Rect, dst_rect: Rect, allow_map: bool) {
        if src_rect.is_empty() || dst_rect.is_empty() {
            return;
        }
        if allow_map && src_rect.w == dst_rect.w && src_rect.h == dst_rect.h {
            return self.blit(src, src_rect, dst_rect.x, dst_rect.y);
        }
        let (dw, dh) = (dst_rect.w as i64, dst_rect.h as i64);
        let (sxw, syh) = (src_rect.w as i64, src_rect.h as i64);
        // The source coordinate (before the offset) for destination index i: at most
        // (2^32 - 1) * (2^31 - 1), which fits an i64.
        let col = |i: i64| src_rect.x as i64 + (2 * i + 1) * sxw / (2 * dw);
        let row = |j: i64| src_rect.y as i64 + (2 * j + 1) * syh / (2 * dh);
        // The destination columns and rows that are on the canvas.
        let (i0, i1) = ((-(dst_rect.x as i64)).max(0), (self.width as i64 - dst_rect.x as i64).min(dw));
        let (j0, j1) = ((-(dst_rect.y as i64)).max(0), (self.height as i64 - dst_rect.y as i64).min(dh));
        // The source coordinates grow with the index, so the ones on the picture are contiguous.
        let (sw, sh) = (src.width as i64, src.height as i64);
        let (mut a, mut b) = (i0, i1);
        while a < b && !(0..sw).contains(&col(a)) {
            a += 1;
        }
        while b > a && !(0..sw).contains(&col(b - 1)) {
            b -= 1;
        }
        if a >= b || j0 >= j1 {
            return;
        }
        let n = (b - a) as usize;
        let mut map: Vec<u32> = Vec::new();
        let mapped = allow_map && map.try_reserve_exact(n).is_ok();
        if mapped {
            map.extend((a..b).map(|i| col(i) as u32));
        }
        let x_start = (dst_rect.x as i64 + a) as usize;
        for j in j0..j1 {
            let sy = row(j);
            if !(0..sh).contains(&sy) {
                continue;
            }
            let ty = (dst_rect.y as i64 + j) as usize;
            let from = sy as usize * src.pitch;
            let to = ty * self.pitch + x_start;
            let (Some(s), Some(d)) = (src.pixels.get(from..from + src.width), self.pixels.get_mut(to..to + n)) else {
                continue;
            };
            if mapped {
                for (p, &c) in d.iter_mut().zip(&map) {
                    if let Some(&v) = s.get(c as usize) {
                        *p = v;
                    }
                }
            } else {
                for (k, p) in d.iter_mut().enumerate() {
                    if let Some(&v) = s.get(col(a + k as i64) as usize) {
                        *p = v;
                    }
                }
            }
        }
    }
}
