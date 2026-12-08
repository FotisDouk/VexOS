//! The triangle and line rasteriser: screen-space vertices in 28.4 sub-pixels, edge functions with
//! the top-left fill rule, a depth test `<=`, flat or Gouraud colour, and textures that are
//! perspective-correct per 16-pixel span.
//!
//! Per row the covered pixels are found exactly from the three edge functions (one divide each),
//! then every attribute is computed exactly at both ends of the run and stepped linearly in
//! between, so values never leave the range of the triangle's corners.

use super::Texture;
use crate::canvas::Canvas;

/// The largest depth value (the far plane); the depth buffer is cleared to `i32::MAX`.
pub const DEPTH_MAX: i32 = 1 << 24;

/// Screen coordinates are clamped to `-COORD_MAX..=COORD_MAX` (28.4, so +-131,072 pixels).
pub(crate) const COORD_MAX: i32 = 1 << 21;

/// Texture coordinates (16.16, 1.0 = the whole texture) are clamped to +-256.0.
pub(crate) const UV_MAX: i32 = 1 << 24;

/// The pixels between two exact perspective divides on a textured row.
const SPAN: i64 = 16;

/// A vertex as the rasteriser sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rv {
    /// 28.4 sub-pixels; the centre of pixel `x` is `x * 16 + 8`.
    pub x: i32,
    pub y: i32,
    /// `0..=DEPTH_MAX`, linear in screen space.
    pub z: i32,
    /// Proportional to `1 / w`, at least 1: only the ratios between the three corners matter.
    pub q: i32,
    /// The colour as 8.8 per channel (`255 << 8` is full).
    pub c: [i32; 3],
    /// Texture coordinates, 16.16.
    pub u: i32,
    pub v: i32,
}

fn orient(a: &Rv, b: &Rv, px: i64, py: i64) -> i64 {
    (b.x as i64 - a.x as i64) * (py - a.y as i64) - (b.y as i64 - a.y as i64) * (px - a.x as i64)
}

/// `n * m / d` for `d > 0`, rounded toward minus infinity, in `i64` when the product fits.
fn mul_div(n: i64, m: i64, d: i64) -> i64 {
    match n.checked_mul(m) {
        Some(p) => p.div_euclid(d),
        None => ((n as i128 * m as i128).div_euclid(d as i128)) as i64,
    }
}

fn ceil_div(n: i64, d: i64) -> i64 {
    -((-n).div_euclid(d))
}

/// One 8.8 channel to 0..=255.
fn ch8(c: i64) -> u32 {
    ((c + 128) >> 8).clamp(0, 255) as u32
}

fn pack(c: [i64; 3]) -> u32 {
    ch8(c[0]) << 16 | ch8(c[1]) << 8 | ch8(c[2])
}

/// `texel` times the shade `s` (0..=255 per channel; 255 keeps the texel).
fn modulate(texel: u32, s: u32) -> u32 {
    let ch = |shift: u32| {
        let t = (texel >> shift) & 0xFF;
        let k = (s >> shift) & 0xFF;
        ((t * (k + (k >> 7))) >> 8) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// A value stepped linearly from `a` (at step 0) to `b` (at step `n`), 16 fraction bits.
#[derive(Clone, Copy)]
struct Lerp {
    acc: i64,
    step: i64,
}

impl Lerp {
    fn new(a: i64, b: i64, n: i64) -> Lerp {
        let step = if n > 0 { ((b - a) << 16) / n } else { 0 };
        Lerp { acc: a << 16, step }
    }

    #[inline(always)]
    fn get(&self) -> i64 {
        self.acc >> 16
    }

    #[inline(always)]
    fn next(&mut self) {
        self.acc += self.step;
    }
}

/// Fills a triangle of either winding. Returns whether it covered any pixel centre. `depth`, if
/// given, has `canvas.width()` entries per row. The canvas (and the depth buffer) may be a band
/// of the picture: its rows are the picture's rows from `top` on.
pub(crate) fn fill(canvas: &mut Canvas, mut depth: Option<&mut [i32]>, tri: &[Rv; 3], tex: Option<&Texture>, top: i64) -> bool {
    let (w, h) = (canvas.width() as i64, canvas.height() as i64);
    if w == 0 || h == 0 {
        return false;
    }
    let mut v = *tri;
    for p in &mut v {
        p.x = p.x.clamp(-COORD_MAX, COORD_MAX);
        p.y = p.y.clamp(-COORD_MAX, COORD_MAX);
        p.z = p.z.clamp(0, DEPTH_MAX);
        p.q = p.q.max(1);
        p.u = p.u.clamp(-UV_MAX, UV_MAX);
        p.v = p.v.clamp(-UV_MAX, UV_MAX);
    }
    let mut area = orient(&v[0], &v[1], v[2].x as i64, v[2].y as i64);
    if area == 0 {
        return false;
    }
    if area < 0 {
        v.swap(1, 2);
        area = -area;
    }
    // The pixels whose centres can be inside.
    let min_x = v.iter().map(|p| p.x as i64).min().unwrap_or(0);
    let max_x = v.iter().map(|p| p.x as i64).max().unwrap_or(0);
    let min_y = v.iter().map(|p| p.y as i64).min().unwrap_or(0);
    let max_y = v.iter().map(|p| p.y as i64).max().unwrap_or(0);
    let x_lo = ceil_div(min_x - 8, 16).max(0);
    let x_hi = (max_x - 8).div_euclid(16).min(w - 1);
    let y_lo = ceil_div(min_y - 8, 16).max(top);
    let y_hi = (max_y - 8).div_euclid(16).min(top + h - 1);
    if x_lo > x_hi || y_lo > y_hi {
        return false;
    }

    // Edge i is opposite corner i, from corner i+1 to corner i+2: E_i(p) = dx*(py-ay) - dy*(px-ax),
    // positive inside, equal to `area` at corner i. Top or left edges include their own pixels.
    let mut dx = [0i64; 3];
    let mut dy = [0i64; 3];
    let mut ax = [0i64; 3];
    let mut ay = [0i64; 3];
    let mut bias = [0i64; 3];
    for i in 0..3 {
        let (a, b) = (&v[(i + 1) % 3], &v[(i + 2) % 3]);
        dx[i] = b.x as i64 - a.x as i64;
        dy[i] = b.y as i64 - a.y as i64;
        ax[i] = a.x as i64;
        ay[i] = a.y as i64;
        let top_left = (dy[i] == 0 && dx[i] > 0) || dy[i] < 0;
        bias[i] = if top_left { 0 } else { -1 };
    }

    let flat = v[0].c == v[1].c && v[1].c == v[2].c;
    let flat_rgb = pack([v[0].c[0] as i64, v[0].c[1] as i64, v[0].c[2] as i64]);
    // Texture constants: U_i = u_i * q_i * tw (16.16 texels times q), likewise V_i.
    let tex_k = tex.map(|t| {
        let (tw, th) = (t.view.width() as i128, t.view.height() as i128);
        let mut cu = [0i128; 3];
        let mut cv = [0i128; 3];
        let mut q = [0i128; 3];
        for i in 0..3 {
            q[i] = v[i].q as i128;
            cu[i] = v[i].u as i128 * q[i] * tw;
            cv[i] = v[i].v as i128 * q[i] * th;
        }
        (cu, cv, q)
    });
    let white = flat && flat_rgb == 0xFF_FFFF;

    let pitch = canvas.pitch();
    let wu = w as usize;
    let pixels = canvas.pixels_mut();
    let mut drew = false;
    for y in y_lo..=y_hi {
        let py = y * 16 + 8;
        // E_i(x) = c[i] + s[i] * x for the pixel centre of column x.
        let mut c = [0i64; 3];
        let mut s = [0i64; 3];
        for i in 0..3 {
            s[i] = -16 * dy[i];
            c[i] = dx[i] * (py - ay[i]) - dy[i] * (8 - ax[i]);
        }
        let (mut lo, mut hi) = (x_lo, x_hi);
        let mut empty = false;
        for i in 0..3 {
            let cb = c[i] + bias[i];
            if s[i] > 0 {
                lo = lo.max(ceil_div(-cb, s[i]));
            } else if s[i] < 0 {
                hi = hi.min(cb.div_euclid(-s[i]));
            } else if cb < 0 {
                empty = true;
            }
        }
        if empty || lo > hi {
            continue;
        }
        drew = true;
        // Barycentric weights (sum 2^30) at a column of this row.
        let weights = |x: i64| -> [i64; 3] {
            let e0 = (c[0] + s[0] * x).max(0);
            let e1 = (c[1] + s[1] * x).max(0);
            let l0 = mul_div(e0, 1 << 30, area);
            let l1 = mul_div(e1, 1 << 30, area).min((1 << 30) - l0);
            [l0, l1, (1 << 30) - l0 - l1]
        };
        let at = |l: &[i64; 3], a: [i64; 3]| (l[0] * a[0] + l[1] * a[1] + l[2] * a[2] + (1 << 29)) >> 30;
        let (la, lb) = (weights(lo), weights(hi));
        let n = hi - lo;
        let zs = [v[0].z as i64, v[1].z as i64, v[2].z as i64];
        let mut z = Lerp::new(at(&la, zs), at(&lb, zs), n);
        let mut col = [Lerp { acc: 0, step: 0 }; 3];
        if !flat {
            for (k, l) in col.iter_mut().enumerate() {
                let cs = [v[0].c[k] as i64, v[1].c[k] as i64, v[2].c[k] as i64];
                *l = Lerp::new(at(&la, cs), at(&lb, cs), n);
            }
        }
        let row_start = (y - top) as usize * pitch;
        let Some(row) = pixels.get_mut(row_start + lo as usize..row_start + hi as usize + 1) else { continue };
        let mut drow = match depth.as_deref_mut() {
            Some(d) => {
                let ds = (y - top) as usize * wu;
                match d.get_mut(ds + lo as usize..ds + hi as usize + 1) {
                    Some(r) => Some(r),
                    None => continue,
                }
            }
            None => None,
        };
        // Whether pixel k passes the depth test (and records it).
        let mut test = |k: usize, zv: i64| -> bool {
            match drow.as_deref_mut() {
                Some(d) => {
                    let zv = zv as i32;
                    if zv <= d[k] {
                        d[k] = zv;
                        true
                    } else {
                        false
                    }
                }
                None => true,
            }
        };
        let shade = |col: &[Lerp; 3]| if flat { flat_rgb } else { pack([col[0].get(), col[1].get(), col[2].get()]) };
        match (tex, &tex_k) {
            (Some(t), Some((cu, cv, q))) => {
                // u, v in 16.16 texels at column x, exact.
                let uv_at = |x: i64| -> (i64, i64) {
                    let e = [(c[0] + s[0] * x).max(0) as i128, (c[1] + s[1] * x).max(0) as i128, (c[2] + s[2] * x).max(0) as i128];
                    let den = e[0] * q[0] + e[1] * q[1] + e[2] * q[2];
                    if den <= 0 {
                        return ((cu[0] / q[0]) as i64, (cv[0] / q[0]) as i64);
                    }
                    let nu = e[0] * cu[0] + e[1] * cu[1] + e[2] * cu[2];
                    let nv = e[0] * cv[0] + e[1] * cv[1] + e[2] * cv[2];
                    (nu.div_euclid(den) as i64, nv.div_euclid(den) as i64)
                };
                let mut plot = |k: usize, u: i64, vv: i64, z: i64, col: &[Lerp; 3], row: &mut [u32]| {
                    if test(k, z) {
                        let texel = t.sample(u, vv);
                        row[k] = if white { texel } else { modulate(texel, shade(col)) };
                    }
                };
                let mut x = lo;
                let (mut u0, mut v0) = uv_at(x);
                while x < hi {
                    let x1 = (x + SPAN).min(hi);
                    let (u1, v1) = uv_at(x1);
                    let m = x1 - x;
                    let mut lu = Lerp::new(u0, u1, m);
                    let mut lv = Lerp::new(v0, v1, m);
                    for _ in 0..m {
                        plot((x - lo) as usize, lu.get(), lv.get(), z.get(), &col, row);
                        lu.next();
                        lv.next();
                        z.next();
                        for l in &mut col {
                            l.next();
                        }
                        x += 1;
                    }
                    (u0, v0) = (u1, v1);
                }
                plot((hi - lo) as usize, u0, v0, z.get(), &col, row);
            }
            _ if flat => {
                for (k, p) in row.iter_mut().enumerate() {
                    if test(k, z.get()) {
                        *p = flat_rgb;
                    }
                    z.next();
                }
            }
            _ => {
                for (k, p) in row.iter_mut().enumerate() {
                    if test(k, z.get()) {
                        *p = pack([col[0].get(), col[1].get(), col[2].get()]);
                    }
                    z.next();
                    for l in &mut col {
                        l.next();
                    }
                }
            }
        }
    }
    drew
}

/// A line between the pixels that hold `a` and `b`, both ends included, with depth and colour
/// stepped along it. Only the part on the picture (`height` rows) is walked, and only the rows
/// of the canvas drawn: a band of the picture from row `top` on, or all of it.
pub(crate) fn line(canvas: &mut Canvas, mut depth: Option<&mut [i32]>, a: &Rv, b: &Rv, top: i64, height: usize) {
    let (w, h, rows) = (canvas.width() as i64, height as i64, canvas.height() as i64);
    if w == 0 || h == 0 || rows == 0 {
        return;
    }
    let px = |v: i32| (v.clamp(-COORD_MAX, COORD_MAX) >> 4) as i64;
    let (x0, y0, x1, y1) = (px(a.x), px(a.y), px(b.x), px(b.y));
    let (dx, dy) = (x1 - x0, y1 - y0);
    let n = dx.abs().max(dy.abs());
    let x_major = dx.abs() >= dy.abs();
    // the long axis: start, sign, length on the canvas; the short axis: start, total change
    let (m0, sm, len, b0, db) =
        if x_major { (x0, dx.signum(), w, y0, dy) } else { (y0, dy.signum(), h, x0, dx) };
    let (mut lo, mut hi) = (0i64, n);
    if sm >= 0 {
        lo = lo.max(-m0);
        hi = hi.min(len - 1 - m0);
    } else {
        lo = lo.max(m0 - (len - 1));
        hi = hi.min(m0);
    }
    if lo > hi {
        return;
    }
    let za = a.z.clamp(0, DEPTH_MAX) as i64;
    let zb = b.z.clamp(0, DEPTH_MAX) as i64;
    let lerp_from = |p: i64, q: i64| {
        let mut l = Lerp::new(p, q, n);
        l.acc += l.step * lo;
        l
    };
    let mut z = lerp_from(za, zb);
    let mut col = [0, 1, 2].map(|k| lerp_from(a.c[k] as i64, b.c[k] as i64));
    let pitch = canvas.pitch();
    let wu = w as usize;
    let pixels = canvas.pixels_mut();
    for i in lo..=hi {
        let m = m0 + sm * i;
        let o = if n == 0 { b0 } else { b0 + (2 * db * i + n).div_euclid(2 * n) };
        let (x, y) = if x_major { (m, o) } else { (o, m) };
        if (0..w).contains(&x) && (top..top + rows).contains(&y) {
            let y = y - top;
            let zv = z.get() as i32;
            let pass = match depth.as_deref_mut() {
                Some(d) => match d.get_mut(y as usize * wu + x as usize) {
                    Some(dv) if zv <= *dv => {
                        *dv = zv;
                        true
                    }
                    _ => false,
                },
                None => true,
            };
            if pass {
                if let Some(p) = pixels.get_mut(y as usize * pitch + x as usize) {
                    *p = pack([col[0].get(), col[1].get(), col[2].get()]);
                }
            }
        }
        z.next();
        for l in &mut col {
            l.next();
        }
    }
}
