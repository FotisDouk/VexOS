//! View space, clipping and projection.
//!
//! View space is the camera's: `x` right, `y` up, `d` the distance in front of the camera, all
//! 16.16 in `i64` and clamped to +-[`LIMIT`]. A polygon is clipped against the near and far planes
//! and a guard band around the screen (the screen grown by its longer side on every edge), then
//! projected to 28.4 screen coordinates, a depth `0..=DEPTH_MAX` and a `q` for perspective-correct
//! textures.

use super::raster::{Rv, COORD_MAX, DEPTH_MAX};
use super::Camera;
use crate::fixed::{cos, sin, ONE};

/// View-space coordinates are clamped to +-2^44 (2^28 units).
pub(crate) const LIMIT: i64 = 1 << 44;

/// The smallest near plane: 1/512 unit.
pub(crate) const MIN_NEAR: i32 = ONE / 512;

/// A clipped polygon has at most 3 + 6 corners (one more per plane).
pub(crate) const MAX_POLY: usize = 9;

/// A polygon corner in view space.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Cv {
    pub x: i64,
    pub y: i64,
    pub d: i64,
    /// The colour, 8.8 per channel.
    pub c: [i32; 3],
    pub u: i32,
    pub v: i32,
    /// Whether the edge from this corner to the next is part of the original triangle (drawn in
    /// wireframe), not one made by a clip plane.
    pub edge: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Poly {
    pub v: [Cv; MAX_POLY],
    pub n: usize,
}

impl Poly {
    pub fn new(a: Cv, b: Cv, c: Cv) -> Poly {
        let mut v = [Cv::default(); MAX_POLY];
        v[0] = a;
        v[1] = b;
        v[2] = c;
        Poly { v, n: 3 }
    }

    fn push(&mut self, p: Cv) {
        if self.n < MAX_POLY {
            self.v[self.n] = p;
            self.n += 1;
        }
    }
}

/// `n / d` for `d > 0`, rounded to nearest (halves up).
fn div_round(n: i128, d: i128) -> i128 {
    (2 * n + d).div_euclid(2 * d)
}

/// The projection for one target size and camera.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Proj {
    w: i64,
    h: i64,
    /// The focal length in pixels, 16.16.
    f16: i64,
    /// Half the guard band's width and height in pixels, 16.16.
    kx: i64,
    ky: i64,
    pub near: i64,
    pub far: i64,
}

impl Proj {
    /// For a `w` x `h` target (both at least 1). The field of view is clamped to 1-179 degrees,
    /// the near plane to at least [`MIN_NEAR`], the far plane to beyond the near one.
    pub fn new(w: usize, h: usize, cam: &Camera) -> Proj {
        let (w, h) = (w.max(1) as i64, h.max(1) as i64);
        let fov = cam.fov.clamp(ONE / 360, ONE * 179 / 360);
        let half = fov / 2;
        let f16 = h * 32768 * cos(half) as i64 / (sin(half) as i64).max(1);
        let g = w.max(h);
        let near = cam.near.clamp(MIN_NEAR, i32::MAX - 1) as i64;
        let far = (cam.far as i64).clamp(near + 1, i32::MAX as i64);
        Proj { w, h, f16, kx: w * 32768 + g * 65536, ky: h * 32768 + g * 65536, near, far }
    }

    /// The signed distance to clip plane `plane` (0 near, 1 far, 2 left, 3 right, 4 top,
    /// 5 bottom), in some positive multiple of units: inside when `>= 0`.
    fn dist(&self, plane: usize, p: &Cv) -> i128 {
        let (x, y, d) = (p.x as i128, p.y as i128, p.d as i128);
        let f = self.f16 as i128;
        match plane {
            0 => d - self.near as i128,
            1 => self.far as i128 - d,
            2 => x * f + self.kx as i128 * d,
            3 => self.kx as i128 * d - x * f,
            4 => self.ky as i128 * d - y * f,
            _ => y * f + self.ky as i128 * d,
        }
    }

    /// Bit `n` set: outside plane `n`.
    pub fn outcode(&self, p: &Cv) -> u8 {
        (0..6).fold(0, |oc, plane| if self.dist(plane, p) < 0 { oc | 1 << plane } else { oc })
    }

    /// Clips `poly` against the planes in `planes` (outcode bits). Fewer than 3 corners left means
    /// nothing is visible.
    pub fn clip(&self, poly: &mut Poly, planes: u8) {
        for plane in 0..6 {
            if planes & 1 << plane == 0 || poly.n < 3 {
                continue;
            }
            let src = *poly;
            poly.n = 0;
            for i in 0..src.n {
                let (a, b) = (&src.v[i], &src.v[(i + 1) % src.n]);
                let (da, db) = (self.dist(plane, a), self.dist(plane, b));
                if da >= 0 {
                    poly.push(*a);
                    if db < 0 {
                        let mut p = cut(a, b, da, db);
                        p.edge = false;
                        poly.push(p);
                    }
                } else if db >= 0 {
                    // always computed from the inside corner, so two triangles sharing this edge
                    // get the same new corner
                    let mut p = cut(b, a, db, da);
                    p.edge = a.edge;
                    poly.push(p);
                }
            }
        }
    }

    /// To the screen. Corners nearer than the near plane (only by rounding after clipping) are
    /// treated as on it.
    pub fn project(&self, p: &Cv) -> Rv {
        let d = p.d.max(self.near);
        let den = d as i128 * 4096;
        let f = self.f16 as i128;
        let clamp = |v: i128| v.clamp(-COORD_MAX as i128, COORD_MAX as i128) as i32;
        let sx = self.w as i128 * 8 + div_round(p.x as i128 * f, den);
        let sy = self.h as i128 * 8 - div_round(p.y as i128 * f, den);
        let z = DEPTH_MAX as i128 * self.far as i128 * (d - self.near) as i128
            / (d as i128 * (self.far - self.near) as i128);
        Rv {
            x: clamp(sx),
            y: clamp(sy),
            z: z.clamp(0, DEPTH_MAX as i128) as i32,
            q: ((1i64 << 38) / d).clamp(1, i32::MAX as i64) as i32,
            c: p.c,
            u: p.u,
            v: p.v,
        }
    }
}

/// The point where the edge from `a` (inside, distance `da >= 0`) to `b` (outside, `db < 0`)
/// crosses the plane.
fn cut(a: &Cv, b: &Cv, da: i128, db: i128) -> Cv {
    let t = (da << 30) / (da - db); // 0..=2^30
    let li = |p: i64, q: i64| p + ((((q - p) as i128) * t) >> 30) as i64;
    let l = |p: i32, q: i32| p + (((q as i64 - p as i64) * t as i64) >> 30) as i32;
    Cv {
        x: li(a.x, b.x),
        y: li(a.y, b.y),
        d: li(a.d, b.d),
        c: [l(a.c[0], b.c[0]), l(a.c[1], b.c[1]), l(a.c[2], b.c[2])],
        u: l(a.u, b.u),
        v: l(a.v, b.v),
        edge: a.edge,
    }
}
