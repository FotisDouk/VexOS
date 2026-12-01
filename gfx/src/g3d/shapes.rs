//! Built-in shapes for the 3D demo and the tests: every face counter-clockwise from outside, with
//! unit normals and texture coordinates. Sizes are 16.16; the meshes use [`super::NORMALS`].

use super::Vertex;
use crate::canvas::Bitmap;
use crate::fixed::{cos, mul, sin, unit, Vec3, ONE};
use alloc::vec::Vec;

fn v3(x: i32, y: i32, z: i32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// A cube from -1 to 1 on each axis: 4 vertices per face (so each face has its own colour, normal
/// and texture corners) and 2 triangles per face. Faces in the order +X, -X, +Y, -Y, +Z, -Z; each
/// face's texture is upright when seen from outside with +Y up (the top and bottom: +Z down).
pub fn cube(colors: [u32; 6]) -> ([Vertex; 24], [u32; 36]) {
    let o = ONE;
    // normal, right, up (right x up = normal, so the corners run counter-clockwise)
    let faces = [
        (v3(o, 0, 0), v3(0, 0, -o), v3(0, o, 0)),
        (v3(-o, 0, 0), v3(0, 0, o), v3(0, o, 0)),
        (v3(0, o, 0), v3(o, 0, 0), v3(0, 0, -o)),
        (v3(0, -o, 0), v3(o, 0, 0), v3(0, 0, o)),
        (v3(0, 0, o), v3(o, 0, 0), v3(0, o, 0)),
        (v3(0, 0, -o), v3(-o, 0, 0), v3(0, o, 0)),
    ];
    let mut verts = [Vertex::default(); 24];
    let mut idx = [0u32; 36];
    for (f, &(n, r, u)) in faces.iter().enumerate() {
        for (k, (sr, su)) in [(-1, -1), (1, -1), (1, 1), (-1, 1)].into_iter().enumerate() {
            let pos = v3(n.x + sr * r.x + su * u.x, n.y + sr * r.y + su * u.y, n.z + sr * r.z + su * u.z);
            verts[4 * f + k] = Vertex { pos, rgb: colors[f], normal: n, u: (sr + 1) * o / 2, v: (1 - su) * o / 2 };
        }
        let b = 4 * f as u32;
        idx[6 * f..6 * f + 6].copy_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    (verts, idx)
}

/// A square pyramid: the base from -1 to 1 at y = -1, the apex at (0, 1, 0). Colours: the sides
/// facing +Z, +X, -Z and -X, then the base.
pub fn pyramid(colors: [u32; 5]) -> ([Vertex; 16], [u32; 18]) {
    let o = ONE;
    let apex = v3(0, o, 0);
    let base = [v3(-o, -o, o), v3(o, -o, o), v3(o, -o, -o), v3(-o, -o, -o)];
    let mut verts = [Vertex::default(); 16];
    let mut idx = [0u32; 18];
    let normal = |a: Vec3, b: Vec3, c: Vec3| {
        let e1 = [b.x - a.x, b.y - a.y, b.z - a.z].map(|v| v as i128);
        let e2 = [c.x - a.x, c.y - a.y, c.z - a.z].map(|v| v as i128);
        let (x, y, z) = unit(e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]);
        v3(x, y, z)
    };
    for s in 0..4 {
        let (a, b) = (base[s], base[(s + 1) % 4]);
        let n = normal(a, b, apex);
        let corners = [(a, 0, o), (b, o, o), (apex, o / 2, 0)];
        for (k, &(pos, u, v)) in corners.iter().enumerate() {
            verts[3 * s + k] = Vertex { pos, rgb: colors[s], normal: n, u, v };
        }
        let i = 3 * s as u32;
        idx[3 * s..3 * s + 3].copy_from_slice(&[i, i + 1, i + 2]);
    }
    let n = v3(0, -o, 0);
    for (k, &p) in [base[0], base[3], base[2], base[1]].iter().enumerate() {
        let (u, v) = ((p.x + o) / 2, (p.z + o) / 2);
        verts[12 + k] = Vertex { pos: p, rgb: colors[4], normal: n, u, v };
    }
    idx[12..].copy_from_slice(&[12, 13, 14, 12, 14, 15]);
    (verts, idx)
}

/// Vertex and index lists with room for `nv` and `ni`, or `None`.
fn lists(nv: usize, ni: usize) -> Option<(Vec<Vertex>, Vec<u32>)> {
    let mut v = Vec::new();
    v.try_reserve_exact(nv).ok()?;
    let mut i = Vec::new();
    i.try_reserve_exact(ni).ok()?;
    Some((v, i))
}

/// Quads of a `(a+1) x (b+1)` vertex grid as two triangles each. Unflipped, the corners `(i, j)`,
/// `(i, j+1)`, `(i+1, j+1)`, `(i+1, j)` run counter-clockwise from outside; `flip` reverses that.
/// `keep(i, half)` drops degenerate triangles.
fn grid(idx: &mut Vec<u32>, a: usize, b: usize, flip: bool, keep: impl Fn(usize, usize) -> bool) {
    let at = |i: usize, j: usize| (i * (b + 1) + j) as u32;
    for i in 0..a {
        for j in 0..b {
            let (p, mut q, r, mut s) = (at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j));
            if flip {
                core::mem::swap(&mut q, &mut s);
            }
            if keep(i, 0) {
                idx.extend_from_slice(&[p, q, r]);
            }
            if keep(i, 1) {
                idx.extend_from_slice(&[p, r, s]);
            }
        }
    }
}

/// A torus around the Y axis: ring radius `major`, tube radius `minor` (16.16), `rings` steps
/// around the ring and `sides` around the tube (each 3 to 254), so `2 * rings * sides` triangles
/// (20 x 15 gives 600). `None` if the memory is not there.
pub fn torus(major: i32, minor: i32, rings: usize, sides: usize, rgb: u32) -> Option<(Vec<Vertex>, Vec<u32>)> {
    let (rings, sides) = (rings.clamp(3, 254), sides.clamp(3, 254));
    let (mut verts, mut idx) = lists((rings + 1) * (sides + 1), 6 * rings * sides)?;
    for i in 0..=rings {
        let t = (i * ONE as usize / rings) as i32;
        let (ct, st) = (cos(t), sin(t));
        for j in 0..=sides {
            let p = (j * ONE as usize / sides) as i32;
            let (cp, sp) = (cos(p), sin(p));
            let ring = major.saturating_add(mul(minor, cp));
            verts.push(Vertex {
                pos: v3(mul(ring, ct), mul(minor, sp), mul(ring, st)),
                rgb,
                normal: v3(mul(cp, ct), sp, mul(cp, st)),
                u: t,
                v: p,
            });
        }
    }
    // (i, j+1) is further around the tube (up on the outside), (i+1, j) further around the ring
    grid(&mut idx, rings, sides, false, |_, _| true);
    Some((verts, idx))
}

/// A sphere of `radius` (16.16) around the origin: `stacks` bands from the top to the bottom
/// (2 to 254) and `slices` around the Y axis (3 to 254), so `2 * slices * (stacks - 1)` triangles
/// (12 x 22 gives 484). `None` if the memory is not there.
pub fn sphere(radius: i32, stacks: usize, slices: usize, rgb: u32) -> Option<(Vec<Vertex>, Vec<u32>)> {
    let (stacks, slices) = (stacks.clamp(2, 254), slices.clamp(3, 254));
    let (mut verts, mut idx) = lists((stacks + 1) * (slices + 1), 6 * slices * (stacks - 1))?;
    for i in 0..=stacks {
        let a = (i * (ONE as usize / 2) / stacks) as i32;
        let (y, ring) = (cos(a), sin(a));
        for j in 0..=slices {
            let b = (j * ONE as usize / slices) as i32;
            let n = v3(mul(ring, sin(b)), y, mul(ring, cos(b)));
            verts.push(Vertex {
                pos: v3(mul(n.x, radius), mul(n.y, radius), mul(n.z, radius)),
                rgb,
                normal: n,
                u: b,
                v: a * 2,
            });
        }
    }
    // (i, j+1) is to the east, (i+1, j) further south, so the grid runs clockwise from outside;
    // the poles' degenerate halves are dropped
    grid(&mut idx, stacks, slices, true, |i, half| !(i == 0 && half == 1 || i == stacks - 1 && half == 0));
    Some((verts, idx))
}

/// A `size` x `size` checkerboard of `cells` x `cells` squares, colour `a` in the top-left one.
pub fn checkerboard(size: usize, cells: usize, a: u32, b: u32) -> Option<Bitmap> {
    let (size, cells) = (size.max(1), cells.max(1));
    let mut bmp = Bitmap::try_new(size, size, a)?;
    let px = bmp.pixels_mut();
    for y in 0..size {
        for x in 0..size {
            if (x * cells / size + y * cells / size) % 2 == 1 {
                px[y * size + x] = b;
            }
        }
    }
    Some(bmp)
}
