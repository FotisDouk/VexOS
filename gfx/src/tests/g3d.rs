//! The renderer's exact tests: fill rule, depth, culling, clipping, shading, textures, limits and
//! "bad input never panics". The pictures of whole scenes are in `g3d_golden`.

use super::{assert_art, Buf, Lcg, B, G, R, W};
use crate::fixed::{Vec3, ONE};
use crate::g3d::{
    self, compute_normals, shapes, Camera, Error, Light, Mesh, Renderer, ScreenVertex, Texture, Transform, Vertex,
    DEPTH_MAX, NORMALS, NO_CULL, SMOOTH, WIREFRAME,
};
use crate::{Bitmap, Canvas};
use alloc::vec::Vec;

/// A corner at pixel corner `x`, `y`.
fn sv(x: i32, y: i32, rgb: u32) -> ScreenVertex {
    ScreenVertex { x: x * 16, y: y * 16, rgb, ..Default::default() }
}

/// Full ambient light, no diffuse: vertex colours come out unchanged.
const UNLIT: Light = Light { dir: Vec3::ZERO, ambient: ONE, diffuse: 0 };

fn vert(x: i32, y: i32, z: i32, rgb: u32) -> Vertex {
    Vertex::new(Vec3::new(x, y, z), rgb)
}

fn count(buf: &Buf, rgb: u32) -> usize {
    (0..buf.h).map(|y| (0..buf.w).filter(|&x| buf.v[y * buf.pitch + x] == rgb).count()).sum()
}

fn drawn(buf: &Buf) -> Vec<u32> {
    let mut v: Vec<u32> = (0..buf.h).flat_map(|y| (0..buf.w).map(move |x| (x, y))).map(|(x, y)| buf.v[y * buf.pitch + x]).filter(|&p| p != 0).collect();
    v.sort_unstable();
    v
}

fn distinct(buf: &Buf) -> usize {
    let mut v = drawn(buf);
    v.dedup();
    v.len()
}

#[test]
fn triangle_fills_exact_pixels() {
    let mut r = Renderer::new();
    // the square 0..6 split along its diagonal; the hypotenuse's pixel centres (x + y = 5) go to
    // the second triangle, for which it is a top-left edge
    let mut a = Buf::new(8, 7, 10);
    let mut b = Buf::new(8, 7, 10);
    assert_eq!(r.draw_screen_triangle(&mut a.canvas(), &[sv(0, 0, R), sv(6, 0, R), sv(0, 6, R)], None, false), Ok(true));
    assert_eq!(r.draw_screen_triangle(&mut b.canvas(), &[sv(6, 0, G), sv(6, 6, G), sv(0, 6, G)], None, false), Ok(true));
    assert_art(&a, &["RRRRR...", "RRRR....", "RRR.....", "RR......", "R.......", "........", "........"]);
    assert_art(&b, &[".....G..", "....GG..", "...GGG..", "..GGGG..", ".GGGGG..", "GGGGGG..", "........"]);
    assert!(a.padding_intact() && b.padding_intact());
    // the winding does not matter
    let mut c = Buf::new(8, 7, 8);
    r.draw_screen_triangle(&mut c.canvas(), &[sv(0, 0, R), sv(0, 6, R), sv(6, 0, R)], None, false).unwrap();
    assert_eq!(c.art(), a.art());
    // sub-pixel corners: only centres inside count
    let mut d = Buf::new(4, 4, 4);
    let tri = [
        ScreenVertex { x: 9, y: 9, rgb: B, ..Default::default() },
        ScreenVertex { x: 40, y: 9, rgb: B, ..Default::default() },
        ScreenVertex { x: 9, y: 40, rgb: B, ..Default::default() },
    ];
    r.draw_screen_triangle(&mut d.canvas(), &tri, None, false).unwrap();
    assert_art(&d, &["....", ".B..", "....", "...."]);
    // degenerate ones draw nothing
    let mut e = Buf::new(4, 4, 4);
    assert_eq!(r.draw_screen_triangle(&mut e.canvas(), &[sv(0, 0, W), sv(2, 2, W), sv(4, 4, W)], None, false), Ok(false));
    assert_eq!(r.draw_screen_triangle(&mut e.canvas(), &[sv(1, 1, W), sv(1, 1, W), sv(1, 1, W)], None, false), Ok(false));
    assert_eq!(count(&e, W), 0);
}

/// Which pixels a triangle covers.
fn coverage(r: &mut Renderer, w: usize, h: usize, p: [(i32, i32); 3]) -> Vec<bool> {
    let mut buf = Buf::new(w, h, w);
    let tri = p.map(|(x, y)| ScreenVertex { x, y, rgb: W, ..Default::default() });
    r.draw_screen_triangle(&mut buf.canvas(), &tri, None, false).unwrap();
    buf.v.iter().map(|&p| p == W).collect()
}

#[test]
fn shared_edges_cover_each_pixel_once() {
    // A convex quad split along either diagonal covers the same pixels, each exactly once.
    let mut rng = Lcg(11);
    let mut r = Renderer::new();
    let (w, h) = (24usize, 20usize);
    let mut tested = 0;
    while tested < 400 {
        let p: [(i32, i32); 4] = core::array::from_fn(|_| (rng.range(-40, 24 * 16 + 40), rng.range(-40, 20 * 16 + 40)));
        // every corner turns the same way: convex
        let turn = |i: usize| {
            let (a, b, c) = (p[i], p[(i + 1) % 4], p[(i + 2) % 4]);
            (b.0 - a.0) as i64 * (c.1 - a.1) as i64 - (b.1 - a.1) as i64 * (c.0 - a.0) as i64
        };
        let t = [turn(0), turn(1), turn(2), turn(3)];
        if !(t.iter().all(|&v| v > 0) || t.iter().all(|&v| v < 0)) {
            continue;
        }
        tested += 1;
        let abc = coverage(&mut r, w, h, [p[0], p[1], p[2]]);
        let acd = coverage(&mut r, w, h, [p[0], p[2], p[3]]);
        let abd = coverage(&mut r, w, h, [p[0], p[1], p[3]]);
        let bcd = coverage(&mut r, w, h, [p[1], p[2], p[3]]);
        for i in 0..w * h {
            assert!(!(abc[i] && acd[i] || abd[i] && bcd[i]), "pixel {i} drawn twice in {p:?}");
            assert_eq!(abc[i] || acd[i], abd[i] || bcd[i], "pixel {i} differs between the splits of {p:?}");
        }
    }
}

#[test]
fn screen_texture_maps_texels_exactly() {
    // a 4x4 texture on an 8x8 square: every texel is a 2x2 block
    let tex_px: Vec<u32> = (0..16).map(|i| 0x010101 * (i + 1)).collect();
    let tex = Texture::new(crate::View::new(&tex_px, 4, 4, 4).unwrap(), false).unwrap();
    let mut buf = Buf::new(8, 8, 9);
    let c = |x: i32, y: i32| ScreenVertex { x: x * 16, y: y * 16, rgb: W, u: x * ONE / 8, v: y * ONE / 8, q: 7, z: 0 };
    let mut r = Renderer::new();
    r.draw_screen_triangle(&mut buf.canvas(), &[c(0, 0), c(8, 0), c(8, 8)], Some(&tex), false).unwrap();
    r.draw_screen_triangle(&mut buf.canvas(), &[c(0, 0), c(8, 8), c(0, 8)], Some(&tex), false).unwrap();
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(buf.v[y * 9 + x], tex_px[(y / 2) * 4 + x / 2], "pixel {x},{y}");
        }
    }
    // a tint halves it, clamping repeats the edge texel, wrapping repeats the picture
    let tint = |p: ScreenVertex| ScreenVertex { rgb: 0x808080, ..p };
    let mut half = Buf::new(8, 8, 8);
    r.draw_screen_triangle(&mut half.canvas(), &[c(0, 0), c(8, 0), c(8, 8)].map(tint), Some(&tex), false).unwrap();
    assert_eq!(half.v[7], 0x020202); // texel 0x040404 at half
    let far = |x: i32, y: i32| ScreenVertex { u: 2 * x * ONE / 8, v: 2 * y * ONE / 8, ..c(x, y) };
    let clamp = Texture::new(crate::View::new(&tex_px, 4, 4, 4).unwrap(), false).unwrap();
    let wrap = Texture::new(crate::View::new(&tex_px, 4, 4, 4).unwrap(), true).unwrap();
    let mut a = Buf::new(8, 8, 8);
    let mut b = Buf::new(8, 8, 8);
    r.draw_screen_triangle(&mut a.canvas(), &[far(0, 0), far(8, 0), far(8, 8)], Some(&clamp), false).unwrap();
    r.draw_screen_triangle(&mut b.canvas(), &[far(0, 0), far(8, 0), far(8, 8)], Some(&wrap), false).unwrap();
    assert_eq!(a.v[7], tex_px[3]); // u = 1.875: the last column
    assert_eq!(b.v[7], tex_px[3]); // wraps to 0.875: also the last column
    assert_eq!(a.v[5], tex_px[3]); // u = 1.375
    assert_eq!(b.v[5], tex_px[1]); // 0.375
    assert!(Texture::new(crate::View::new(&tex_px, 0, 0, 0).unwrap(), true).is_none());
}

/// A renderer with the default camera and no shading, and a 64x48 picture.
fn scene() -> (Renderer, Buf) {
    let mut r = Renderer::new();
    r.set_light(UNLIT);
    (r, Buf::new(64, 48, 70))
}

#[test]
fn nearer_triangle_wins_in_any_order() {
    let near = [vert(-ONE, -ONE, 0, R), vert(ONE, -ONE, 0, R), vert(0, ONE, 0, R)];
    let far = [vert(-2 * ONE, -2 * ONE, -ONE, G), vert(2 * ONE, -2 * ONE, -ONE, G), vert(0, 2 * ONE, -ONE, G)];
    let mut pictures = Vec::new();
    for order in [[&near, &far], [&far, &near]] {
        let (mut r, mut buf) = scene();
        for t in order {
            assert_eq!(r.draw_triangle(&mut buf.canvas(), t, 0, None), Ok(1));
        }
        assert_eq!(buf.v[24 * 70 + 32], R); // the middle: both cover it
        assert_eq!(buf.v[38 * 70 + 20], G); // only the far one
        assert!(count(&buf, R) > 100 && count(&buf, G) > 100);
        // the depth buffer has the near depth in the middle and nothing in the corner
        let d = r.depth();
        assert!(d[24 * 64 + 32] > 0 && d[24 * 64 + 32] < DEPTH_MAX);
        assert_eq!(d[0], i32::MAX);
        pictures.push(buf.v);
    }
    assert_eq!(pictures[0], pictures[1]);
}

#[test]
fn back_faces_are_culled() {
    let cw = [vert(-ONE, -ONE, 0, R), vert(0, ONE, 0, R), vert(ONE, -ONE, 0, R)];
    let (mut r, mut buf) = scene();
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &cw, 0, None), Ok(0));
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &cw, WIREFRAME, None), Ok(0));
    assert_eq!(count(&buf, R), 0);
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &cw, NO_CULL, None), Ok(1));
    assert!(count(&buf, R) > 100);
    // seen from behind (the camera moved to the other side) the counter-clockwise one is a back face
    let ccw = [cw[0], cw[2], cw[1]];
    let (mut r, mut buf) = scene();
    r.set_camera(Camera { pos: Vec3::new(0, 0, -4 * ONE), ..Camera::DEFAULT });
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &ccw, 0, None), Ok(0));
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &cw, 0, None), Ok(1));
}

#[test]
fn near_plane_clips() {
    // one corner behind the camera (at z = 4)
    let tri = [vert(-ONE, -ONE, 0, R), vert(ONE, -ONE, 0, R), vert(0, -ONE, 10 * ONE, R)];
    let (mut r, mut buf) = scene();
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &tri, NO_CULL, None), Ok(1));
    let n = count(&buf, R);
    assert!(n > 200, "{n} pixels");
    // it reaches the bottom edge of the picture (the part near the camera is big)
    assert!((0..64).any(|x| buf.v[47 * 70 + x] == R));
    assert!(buf.padding_intact());
    // the same in wireframe: the clipped edge is not drawn, the two others are
    let (mut r, mut wire) = scene();
    assert_eq!(r.draw_triangle(&mut wire.canvas(), &tri, NO_CULL | WIREFRAME, None), Ok(1));
    assert!(count(&wire, R) > 20 && count(&wire, R) < n / 2);
    // all of it behind the camera, or beyond the far plane: nothing
    let behind = [vert(-ONE, -ONE, 5 * ONE, R), vert(ONE, -ONE, 6 * ONE, R), vert(0, ONE, 7 * ONE, R)];
    let beyond = [vert(-ONE, -ONE, -200 * ONE, R), vert(ONE, -ONE, -200 * ONE, R), vert(0, ONE, -200 * ONE, R)];
    let (mut r, mut buf) = scene();
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &behind, NO_CULL, None), Ok(0));
    assert_eq!(r.draw_triangle(&mut buf.canvas(), &beyond, NO_CULL, None), Ok(0));
    assert_eq!(count(&buf, 0), 64 * 48);
}

#[test]
fn flat_is_uniform_and_smooth_varies() {
    // a face toward the camera whose corners have different normals
    let mut tri = [vert(-2 * ONE, -ONE, 0, W), vert(2 * ONE, -ONE, 0, W), vert(0, 2 * ONE, 0, W)];
    tri[0].normal = Vec3::new(-ONE, 0, ONE);
    tri[1].normal = Vec3::new(ONE, 0, ONE);
    tri[2].normal = Vec3::new(0, ONE, 0);
    let light = Light { dir: Vec3::new(-ONE, 0, ONE), ambient: ONE / 8, diffuse: ONE * 7 / 8 };
    let mut r = Renderer::new();
    r.set_light(light);
    let mut flat = Buf::new(64, 48, 64);
    let mut smooth = Buf::new(64, 48, 64);
    r.draw_triangle(&mut flat.canvas(), &tri, NORMALS, None).unwrap();
    r.clear_depth();
    r.draw_triangle(&mut smooth.canvas(), &tri, SMOOTH | NORMALS, None).unwrap();
    assert_eq!(distinct(&flat), 1);
    assert!(distinct(&smooth) > 20, "{} colours", distinct(&smooth));
    assert_eq!(drawn(&flat).len(), drawn(&smooth).len()); // the same pixels
    // flat: the face normal is +Z; the light 45 degrees off gives 1/8 + 7/8 * 0.7071 = 74.4%
    let v = drawn(&flat)[0];
    assert!(((v & 0xFF) as i32 - 190).abs() <= 1, "{v:06X}");
    // smooth: brightest at the corner whose normal points at the light, the left one
    let left = smooth.v[33 * 64 + 13] & 0xFF; // near the bottom-left corner (11.2, 34.4)
    let right = smooth.v[33 * 64 + 50] & 0xFF; // near the bottom-right corner (52.8, 34.4)
    assert!(left > 200 && right < 90, "{left} {right}");
}

#[test]
fn textured_quad_shows_its_corners() {
    let px = [R, G, B, W]; // 2x2: top left red, top right green, bottom left blue, bottom right white
    let tex = Texture::new(crate::View::new(&px, 2, 2, 2).unwrap(), false).unwrap();
    let c = |x: i32, y: i32| Vertex { u: (x + 1) * ONE / 2, v: (1 - y) * ONE / 2, ..vert(x * ONE, y * ONE, 0, W) };
    let (mut r, mut buf) = scene();
    // tilted away at the top, so the perspective matters
    let mesh = [c(-1, -1), c(1, -1), c(1, 1), c(-1, -1), c(1, 1), c(-1, 1)];
    let xf = Transform { rot: Vec3::new(-ONE / 10, 0, 0), ..Transform::IDENTITY };
    let n = r.draw_mesh(&mut buf.canvas(), &Mesh { vertices: &mesh, indices: None }, &xf, 0, Some(&tex));
    assert_eq!(n, Ok(2));
    // the corners of what was drawn
    let pts: Vec<(usize, usize)> = (0..48).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| buf.v[y * 70 + x] != 0).collect();
    let (y0, y1) = (pts.iter().map(|p| p.1).min().unwrap(), pts.iter().map(|p| p.1).max().unwrap());
    let row = |y: usize| {
        let xs: Vec<usize> = pts.iter().filter(|p| p.1 == y).map(|p| p.0).collect();
        (*xs.iter().min().unwrap(), *xs.iter().max().unwrap())
    };
    let ((tl, tr), (bl, br)) = (row(y0 + 1), row(y1 - 1));
    assert_eq!(buf.v[(y0 + 1) * 70 + tl + 1], R);
    assert_eq!(buf.v[(y0 + 1) * 70 + tr - 1], G);
    assert_eq!(buf.v[(y1 - 1) * 70 + bl + 1], B);
    assert_eq!(buf.v[(y1 - 1) * 70 + br - 1], W);
    // the top is farther away, so it is narrower, and the texture's middle line is above the
    // picture's middle row (perspective-correct, not affine)
    assert!(tr - tl < br - bl);
    let mid_x = (tl + tr) / 2;
    let first_blue = (y0..=y1).find(|&y| buf.v[y * 70 + mid_x - 1] == B).unwrap();
    assert!(first_blue < (y0 + y1).div_ceil(2), "{first_blue} {y0} {y1}");
}

#[test]
fn cube_shows_three_lit_faces() {
    let (verts, idx) = shapes::cube([W; 6]);
    let mesh = Mesh { vertices: &verts, indices: Some(&idx) };
    for scale in [ONE, -ONE] {
        let mut r = Renderer::new();
        let mut buf = Buf::new(64, 48, 64);
        let xf = Transform { rot: Vec3::new(ONE / 14, ONE / 9, 0), scale, ..Transform::IDENTITY };
        assert_eq!(r.draw_mesh(&mut buf.canvas(), &mesh, &xf, 0, None), Ok(6), "scale {scale}");
        assert_eq!(distinct(&buf), 3, "scale {scale}");
    }
}

#[test]
fn errors_and_limits() {
    let (mut r, mut buf) = scene();
    let v = [vert(0, 0, 0, W); 3];
    let mesh = |vertices, indices| Mesh { vertices, indices };
    let mut c = buf.canvas();
    assert_eq!(r.draw_mesh(&mut c, &mesh(&v, Some(&[0, 1, 3])), &Transform::IDENTITY, 0, None), Err(Error::BadIndex));
    let big = alloc::vec![Vertex::default(); g3d::MAX_VERTICES + 1];
    assert_eq!(r.draw_mesh(&mut c, &mesh(&big, None), &Transform::IDENTITY, 0, None), Err(Error::TooManyVertices));
    let many = alloc::vec![0u32; g3d::MAX_INDICES + 1];
    assert_eq!(r.draw_mesh(&mut c, &mesh(&v, Some(&many)), &Transform::IDENTITY, 0, None), Err(Error::TooManyIndices));
    // big meshes are fine (more than the old limits of 65,535 vertices and 100,000 triangles)
    let max = alloc::vec![Vertex::default(); 200_000];
    let ind = alloc::vec![199_999u32; 600_000];
    assert_eq!(r.draw_mesh(&mut c, &mesh(&max, Some(&ind)), &Transform::IDENTITY, SMOOTH, None), Ok(0));
    // a trailing partial triangle is ignored
    assert_eq!(r.draw_mesh(&mut c, &mesh(&v, Some(&[0, 1])), &Transform::IDENTITY, 0, None), Ok(0));
    // zero-size targets draw nothing and allocate nothing
    for (w, h) in [(0, 0), (0, 5), (5, 0)] {
        let mut px = [0u32; 1];
        let mut c = Canvas::new(&mut px, w, h, w).unwrap();
        let mut r = Renderer::new();
        let tri = [vert(-ONE, -ONE, 0, W), vert(ONE, -ONE, 0, W), vert(0, ONE, 0, W)];
        assert_eq!(r.draw_triangle(&mut c, &tri, 0, None), Ok(0));
        assert_eq!(r.draw_mesh(&mut c, &Mesh { vertices: &tri, indices: None }, &Transform::IDENTITY, 0, None), Ok(0));
        assert_eq!(r.draw_screen_triangle(&mut c, &[sv(0, 0, W), sv(9, 0, W), sv(0, 9, W)], None, true), Ok(false));
        assert!(r.depth().is_empty());
    }
    // too wide
    let mut px = alloc::vec![0u32; g3d::MAX_TARGET + 1];
    let mut c = Canvas::new(&mut px, g3d::MAX_TARGET + 1, 1, g3d::MAX_TARGET + 1).unwrap();
    assert_eq!(r.draw_triangle(&mut c, &v, 0, None), Err(Error::TargetTooBig));
    assert_eq!(r.draw_screen_triangle(&mut c, &[sv(0, 0, W); 3], None, false), Err(Error::TargetTooBig));
}

#[test]
fn depth_buffer_follows_the_canvas() {
    let tri = [vert(-ONE, -ONE, 0, W), vert(ONE, -ONE, 0, W), vert(0, ONE, 0, W)];
    let mut r = Renderer::new();
    let mut a = Buf::new(10, 8, 10);
    r.draw_triangle(&mut a.canvas(), &tri, 0, None).unwrap();
    assert_eq!(r.depth().len(), 80);
    assert!(r.depth().iter().any(|&d| d != i32::MAX));
    r.clear_depth();
    assert!(r.depth().iter().all(|&d| d == i32::MAX));
    let mut b = Buf::new(7, 3, 9);
    r.draw_triangle(&mut b.canvas(), &tri, 0, None).unwrap();
    assert_eq!(r.depth().len(), 21);
    r.free();
    assert!(r.depth().is_empty());
}

#[test]
fn shapes_face_outward() {
    let check = |name: &str, verts: &[Vertex], idx: &[u32], tris: usize| {
        assert_eq!(idx.len(), 3 * tris, "{name}");
        for t in idx.chunks(3) {
            let p = [0, 1, 2].map(|k| verts[t[k] as usize].pos);
            let e1 = [p[1].x - p[0].x, p[1].y - p[0].y, p[1].z - p[0].z].map(|v| v as i64);
            let e2 = [p[2].x - p[0].x, p[2].y - p[0].y, p[2].z - p[0].z].map(|v| v as i64);
            let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            assert!(n != [0; 3], "{name}: degenerate triangle {t:?}");
            for &k in t {
                let vn = verts[k as usize].normal;
                let d = n[0] * vn.x as i64 + n[1] * vn.y as i64 + n[2] * vn.z as i64;
                assert!(d > 0, "{name}: triangle {t:?} faces inward");
            }
        }
        // the normals are unit length
        for v in verts {
            let l = (v.normal.x as i64).pow(2) + (v.normal.y as i64).pow(2) + (v.normal.z as i64).pow(2);
            assert!((l - (ONE as i64).pow(2)).abs() < 1 << 20, "{name}: normal {:?}", v.normal);
        }
    };
    let (v, i) = shapes::cube([W; 6]);
    check("cube", &v, &i, 12);
    let (v, i) = shapes::pyramid([W; 5]);
    check("pyramid", &v, &i, 6);
    let (v, i) = shapes::torus(ONE, ONE * 2 / 5, 20, 15, W).unwrap();
    check("torus", &v, &i, 600);
    let (v, i) = shapes::sphere(ONE, 12, 22, W).unwrap();
    check("sphere", &v, &i, 484);
    // computed normals point the same way as the built-in ones
    let (mut v2, i) = shapes::sphere(ONE, 12, 22, W).unwrap();
    compute_normals(&mut v2, Some(&i));
    for (a, b) in v.iter().zip(&v2).skip(23).take(200) {
        assert!(a.normal.dot(b.normal.normalize()) > ONE * 9 / 10, "{:?} {:?}", a.normal, b.normal);
    }
    let board = shapes::checkerboard(8, 2, R, G).unwrap();
    assert_eq!(board.pixels()[0], R);
    assert_eq!(board.pixels()[4], G);
    assert_eq!(board.pixels()[4 * 8 + 4], R);
}

/// A texture of random size and colours.
fn random_texture(rng: &mut Lcg) -> Bitmap {
    let (w, h) = (rng.range(1, 5) as usize, rng.range(1, 5) as usize);
    let mut b = Bitmap::try_new(w, h, 0).unwrap();
    for p in b.pixels_mut() {
        *p = rng.next() & 0xFF_FFFF;
    }
    b
}

#[test]
fn bad_input_never_panics() {
    // Runs in a debug build, so any arithmetic overflow fails the test too.
    let mut rng = Lcg(3);
    let mut r = Renderer::new();
    for round in 0..4000 {
        let (w, h) = (rng.range(0, 24) as usize, rng.range(0, 24) as usize);
        let mut buf = Buf::new(w, h, w + rng.range(0, 3) as usize);
        // mostly sane scenes near the camera, sometimes anything at all
        let wild = round % 3 == 0;
        let coord = |rng: &mut Lcg| if wild { rng.wild(1 << 20) } else { rng.range(-12 * ONE, 12 * ONE) };
        if round % 5 == 0 {
            r.set_camera(Camera {
                pos: Vec3::new(rng.wild(8 * ONE), rng.wild(8 * ONE), rng.wild(8 * ONE)),
                target: Vec3::new(rng.wild(ONE), rng.wild(ONE), rng.wild(ONE)),
                fov: rng.wild(ONE),
                near: rng.wild(ONE),
                far: rng.wild(1000 * ONE),
            });
            r.set_light(Light {
                dir: Vec3::new(rng.wild(ONE), rng.wild(ONE), rng.wild(ONE)),
                ambient: rng.wild(ONE),
                diffuse: rng.wild(ONE),
            });
        } else if round % 5 == 1 {
            r.set_camera(Camera::DEFAULT);
            r.set_light(Light::DEFAULT);
        }
        let n = rng.range(0, 12) as usize;
        let verts: Vec<Vertex> = (0..n)
            .map(|_| Vertex {
                pos: Vec3::new(coord(&mut rng), coord(&mut rng), coord(&mut rng)),
                rgb: rng.next(),
                normal: Vec3::new(rng.wild(ONE), rng.wild(ONE), rng.wild(ONE)),
                u: rng.wild(4 * ONE),
                v: rng.wild(4 * ONE),
            })
            .collect();
        let idx: Vec<u32> = (0..rng.range(0, 20)).map(|_| rng.range(0, n as i32) as u32).collect();
        let xf = Transform {
            rot: Vec3::new(rng.wild(ONE), rng.wild(ONE), rng.wild(ONE)),
            scale: if wild { rng.wild(4 * ONE) } else { rng.range(-2 * ONE, 2 * ONE) },
            pos: Vec3::new(rng.wild(ONE), rng.wild(ONE), rng.wild(ONE)),
        };
        let flags = rng.next() & 15;
        let tex_bmp = random_texture(&mut rng);
        let tex = Texture::new(tex_bmp.view(), rng.next() & 1 == 0).unwrap();
        let tex = rng.next().is_multiple_of(3).then_some(&tex);
        let indices = (rng.next() & 1 == 0).then_some(&idx[..]);
        let res = r.draw_mesh(&mut buf.canvas(), &Mesh { vertices: &verts, indices }, &xf, flags, tex);
        match res {
            Ok(k) => assert!(k as usize <= indices.map_or(n, |i| i.len()) / 3),
            Err(e) => assert_eq!(e, Error::BadIndex),
        }
        if n >= 3 {
            let tri = [verts[0], verts[1], verts[2]];
            assert!(r.draw_triangle(&mut buf.canvas(), &tri, flags, tex).unwrap() <= 1);
        }
        let s: [ScreenVertex; 3] = core::array::from_fn(|_| ScreenVertex {
            x: rng.wild(600),
            y: rng.wild(600),
            z: rng.wild(DEPTH_MAX),
            q: rng.wild(1000),
            rgb: rng.next(),
            u: rng.wild(4 * ONE),
            v: rng.wild(4 * ONE),
        });
        r.draw_screen_triangle(&mut buf.canvas(), &s, tex, rng.next() & 1 == 0).unwrap();
        assert!(buf.padding_intact(), "round {round}");
        if round % 7 == 0 {
            r.clear_depth();
        }
    }
}

#[test]
fn same_scene_same_pixels() {
    let (verts, idx) = shapes::torus(ONE, ONE / 3, 12, 8, 0x40C080).unwrap();
    let draw = || {
        let mut r = Renderer::new();
        let mut buf = Buf::new(48, 40, 48);
        let xf = Transform { rot: Vec3::new(ONE / 7, ONE / 5, 0), ..Transform::IDENTITY };
        r.draw_mesh(&mut buf.canvas(), &Mesh { vertices: &verts, indices: Some(&idx) }, &xf, SMOOTH | NORMALS, None).unwrap();
        buf.v
    };
    assert_eq!(draw(), draw());
}

static THREAD_RUNS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Runs the jobs on threads, as the kernel runs them on CPUs.
fn on_threads(n: usize, job: &(dyn Fn(usize) + Sync)) {
    THREAD_RUNS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    std::thread::scope(|s| {
        for i in 0..n {
            s.spawn(move || job(i));
        }
    });
}

#[test]
fn bands_draw_the_same_picture() {
    // Scenes: (mesh, transform, flags, textured), drawn by one CPU, then in bands on 4 "CPUs".
    let mut rng = Lcg(77);
    let torus = shapes::torus(ONE, ONE / 3, 40, 24, 0x40C080).unwrap();
    let sphere = shapes::sphere(ONE, 24, 32, 0xC08040).unwrap();
    // over 4096 vertices: they are transformed in parts too
    let big = shapes::sphere(ONE, 70, 90, 0x80C0F0).unwrap();
    assert!(big.0.len() > 4096);
    let (cv, ci) = shapes::cube([R, G, B, W, 0x808080, 0x404040]);
    let cube = (cv.to_vec(), ci.to_vec());
    let mut random = (Vec::new(), Vec::new());
    for i in 0..600 {
        let wild = i % 7 == 0;
        let c = |rng: &mut Lcg| if wild { rng.wild(1 << 20) } else { rng.range(-3 * ONE, 3 * ONE) };
        random.0.push(Vertex::new(Vec3::new(c(&mut rng), c(&mut rng), c(&mut rng)), rng.next() & 0xFF_FFFF));
    }
    random.1 = (0..1500).map(|_| rng.range(0, 599) as u32).collect();
    let tex = shapes::checkerboard(16, 4, R, B).unwrap();
    let turn = Transform { rot: Vec3::new(ONE / 7, ONE / 5, ONE / 11), ..Transform::IDENTITY };
    // near enough that the near plane cuts it
    let close = Transform { pos: Vec3::new(0, 0, -ONE * 4 + ONE / 2), ..turn };
    let scenes: [(&(Vec<Vertex>, Vec<u32>), Transform, u32, bool); 9] = [
        (&big, turn, SMOOTH, false),
        (&torus, turn, SMOOTH, false),
        (&torus, turn, WIREFRAME, false),
        (&sphere, turn, 0, false),
        (&sphere, close, SMOOTH | NO_CULL, false),
        (&cube, turn, 0, true),
        (&cube, close, NO_CULL, true),
        (&random, Transform::IDENTITY, NO_CULL, false),
        (&random, turn, WIREFRAME | NO_CULL, false),
    ];
    let draw = |(mesh, xf, flags, textured): &(&(Vec<Vertex>, Vec<u32>), Transform, u32, bool), w, h| {
        let mut r = Renderer::new();
        let mut buf = Buf::new(w, h, w + 3);
        let t = textured.then(|| Texture::new(tex.view(), true).unwrap());
        let n = r
            .draw_mesh(&mut buf.canvas(), &Mesh { vertices: &mesh.0, indices: Some(&mesh.1) }, xf, *flags, t.as_ref())
            .unwrap();
        (n, buf.v, r.depth().to_vec())
    };
    let sizes = [(97, 83), (160, 120), (33, 200)];
    let one: Vec<_> = scenes.iter().flat_map(|s| sizes.map(|(w, h)| draw(s, w, h))).collect();
    g3d::set_parallel(4, on_threads);
    let banded: Vec<_> = scenes.iter().flat_map(|s| sizes.map(|(w, h)| draw(s, w, h))).collect();
    g3d::set_parallel(1, on_threads);
    // (each draw but the cube's 12 triangles shares out its triangles)
    assert!(THREAD_RUNS.load(core::sync::atomic::Ordering::Relaxed) >= (scenes.len() - 2) * sizes.len());
    for (i, (a, b)) in one.iter().zip(&banded).enumerate() {
        assert_eq!(a.0, b.0, "scene {} size {}: triangles drawn", i / 3, i % 3);
        assert!(a.1 == b.1, "scene {} size {}: pixels", i / 3, i % 3);
        assert!(a.2 == b.2, "scene {} size {}: depth", i / 3, i % 3);
        assert!(a.0 > 0, "scene {} size {} draws something", i / 3, i % 3);
    }
}
