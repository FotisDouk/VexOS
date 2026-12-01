//! Whole 3D scenes compared with reference pictures in `gfx/golden/` (24-bit BMPs, 64x48, so any
//! picture viewer shows them). The renderer is integer-only, so the pictures are bit-exact on every
//! machine and in the kernel.
//!
//! When a scene changes on purpose: `GFX_BLESS=1 cargo test golden` rewrites the references; look
//! at them before committing. A mismatch writes the picture it got to
//! `target/golden-actual/<name>.bmp`.
//!
//! `cargo test --release -- --ignored --nocapture speed` prints the time per frame of a few
//! 640x480 scenes.

use crate::fixed::{Vec3, ONE};
use crate::g3d::{shapes, Camera, Light, Mesh, Renderer, Texture, Transform, Vertex, NORMALS, NO_CULL, SMOOTH, WIREFRAME};
use crate::{Bitmap, Canvas};
use std::path::PathBuf;
use std::vec::Vec;

const W: usize = 64;
const H: usize = 48;
const BACKGROUND: u32 = 0x202830;

/// A picture as a 24-bit bottom-up BMP.
pub(super) fn bmp_bytes(px: &[u32], w: usize, h: usize) -> Vec<u8> {
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(size as u32).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let p = px[y * w + x];
            b.extend_from_slice(&[p as u8, (p >> 8) as u8, (p >> 16) as u8]);
        }
        b.resize(b.len() + row - w * 3, 0);
    }
    b
}

/// Reads back what [`bmp_bytes`] writes.
fn bmp_pixels(b: &[u8]) -> Option<(Vec<u32>, usize, usize)> {
    let le32 = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));
    if b.get(0..2)? != b"BM" || b.get(28..30)? != [24, 0] {
        return None;
    }
    let (off, w, h) = (le32(10)? as usize, le32(18)? as usize, le32(22)? as usize);
    let row = (w * 3).div_ceil(4) * 4;
    let mut px = vec![0u32; w * h];
    for y in 0..h {
        let r = b.get(off + (h - 1 - y) * row..off + (h - 1 - y) * row + w * 3)?;
        for x in 0..w {
            px[y * w + x] = (r[3 * x + 2] as u32) << 16 | (r[3 * x + 1] as u32) << 8 | r[3 * x] as u32;
        }
    }
    Some((px, w, h))
}

#[test]
fn bmp_round_trip() {
    let px: Vec<u32> = (0..15).map(|i| i * 0x0A0B0C).collect();
    assert_eq!(bmp_pixels(&bmp_bytes(&px, 5, 3)), Some((px, 5, 3)));
}

/// Compares a scene with `golden/<name>.bmp`.
#[track_caller]
fn check(name: &str, bmp: &Bitmap) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = dir.join("golden").join(format!("{name}.bmp"));
    let bytes = bmp_bytes(bmp.pixels(), bmp.width(), bmp.height());
    if std::env::var_os("GFX_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        return;
    }
    let want = std::fs::read(&path).ok().and_then(|b| bmp_pixels(&b));
    let same = match &want {
        Some((px, w, h)) => (*w, *h) == (bmp.width(), bmp.height()) && px == bmp.pixels(),
        None => false,
    };
    if !same {
        let out = dir.join("target").join("golden-actual");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(format!("{name}.bmp")), &bytes).unwrap();
        let diff = want.map_or(usize::MAX, |(px, _, _)| px.iter().zip(bmp.pixels()).filter(|(a, b)| a != b).count());
        panic!("{name}: differs from golden/{name}.bmp in {diff} pixels; got target/golden-actual/{name}.bmp");
    }
}

/// A cleared picture, a renderer on it, and the drawing.
fn render(w: usize, h: usize, draw: impl FnOnce(&mut Renderer, &mut Canvas)) -> Bitmap {
    let mut bmp = Bitmap::try_new(w, h, BACKGROUND).unwrap();
    let mut r = Renderer::new();
    draw(&mut r, &mut bmp.canvas());
    bmp
}

const FACES: [u32; 6] = [0xE04040, 0x40C040, 0x4060E0, 0xE0C040, 0xC040C0, 0x40C0C0];

fn cube_xf(t: i32) -> Transform {
    Transform { rot: Vec3::new(ONE / 14 + t, ONE / 9 + 2 * t, 0), ..Transform::IDENTITY }
}

/// A little above the default camera, so the cube's top shows.
const CUBE_CAMERA: Camera = Camera { pos: Vec3::new(0, ONE * 3 / 2, 4 * ONE), ..Camera::DEFAULT };

fn scene_cube(w: usize, h: usize) -> Bitmap {
    let (v, i) = shapes::cube(FACES);
    render(w, h, |r, c| {
        r.set_camera(CUBE_CAMERA);
        r.draw_mesh(c, &Mesh { vertices: &v, indices: Some(&i) }, &cube_xf(0), 0, None).unwrap();
    })
}

fn scene_sphere(w: usize, h: usize) -> Bitmap {
    let (v, i) = shapes::sphere(ONE * 3 / 2, 12, 22, 0xF0F0F0).unwrap();
    render(w, h, |r, c| {
        r.set_light(Light { dir: Vec3::new(-ONE, ONE, ONE), ambient: ONE / 5, diffuse: ONE * 4 / 5 });
        let xf = Transform { rot: Vec3::new(ONE / 16, 0, 0), ..Transform::IDENTITY };
        r.draw_mesh(c, &Mesh { vertices: &v, indices: Some(&i) }, &xf, SMOOTH | NORMALS, None).unwrap();
    })
}

fn scene_torus(w: usize, h: usize) -> Bitmap {
    let (v, i) = shapes::torus(ONE * 6 / 5, ONE * 9 / 20, 20, 15, 0x3A78E0).unwrap();
    render(w, h, |r, c| {
        let xf = Transform { rot: Vec3::new(ONE / 6, ONE / 10, 0), ..Transform::IDENTITY };
        r.draw_mesh(c, &Mesh { vertices: &v, indices: Some(&i) }, &xf, 0, None).unwrap();
    })
}

fn scene_textured_cube(w: usize, h: usize) -> Bitmap {
    let (mut v, i) = shapes::cube([0xFFFFFF; 6]);
    v[16].rgb = 0xFF8080; // one tinted corner on the +Z face: tint and texture together
    let board = shapes::checkerboard(64, 4, 0xF0F0F0, 0xC03030).unwrap();
    let tex = Texture::new(board.view(), true).unwrap();
    render(w, h, |r, c| {
        r.set_camera(CUBE_CAMERA);
        r.draw_mesh(c, &Mesh { vertices: &v, indices: Some(&i) }, &cube_xf(ONE / 40), SMOOTH | NORMALS, Some(&tex))
            .unwrap();
    })
}

/// A textured floor from far away to behind the camera: near-plane and guard-band clipping and
/// perspective-correct texturing.
fn scene_floor(w: usize, h: usize) -> Bitmap {
    let board = shapes::checkerboard(32, 2, 0xE0E0E0, 0x305030).unwrap();
    let tex = Texture::new(board.view(), true).unwrap();
    let corner = |x: i32, z: i32| Vertex { u: x * ONE / 4, v: z * ONE / 4, ..Vertex::new(Vec3::new(x * ONE, -ONE, z * ONE), 0xFFFFFF) };
    let v = [corner(-40, 40), corner(40, 40), corner(40, -40), corner(-40, -40)];
    let i = [0, 1, 2, 0, 2, 3];
    render(w, h, |r, c| {
        r.set_camera(Camera { pos: Vec3::new(0, 0, 0), target: Vec3::new(ONE / 3, -ONE / 4, -ONE), ..Camera::DEFAULT });
        r.set_light(Light { dir: Vec3::new(0, ONE, 0), ambient: ONE / 2, diffuse: ONE / 2 });
        r.draw_mesh(c, &Mesh { vertices: &v, indices: Some(&i) }, &Transform::IDENTITY, 0, Some(&tex)).unwrap();
    })
}

/// Two triangles passing through each other, Gouraud colours, no light.
fn scene_intersect(w: usize, h: usize) -> Bitmap {
    let p = |x: i32, y: i32, z: i32, rgb| Vertex::new(Vec3::new(x * ONE / 4, y * ONE / 4, z * ONE / 4), rgb);
    let a = [p(-8, -6, -6, 0xFF0000), p(8, -6, -6, 0xFFFF00), p(0, 7, 6, 0xFF00FF)];
    let b = [p(-8, 6, -6, 0x00FFFF), p(0, -7, 6, 0x0000FF), p(8, 6, -6, 0x00FF00)];
    render(w, h, |r, c| {
        r.set_light(Light { dir: Vec3::ZERO, ambient: ONE, diffuse: 0 });
        r.draw_triangle(c, &a, NO_CULL | SMOOTH | NORMALS, None).unwrap();
        r.draw_triangle(c, &b, NO_CULL | SMOOTH | NORMALS, None).unwrap();
    })
}

/// A wireframe pyramid behind a solid cube: the lines pass the depth test only where not hidden.
fn scene_wire(w: usize, h: usize) -> Bitmap {
    let (pv, pi) = shapes::pyramid([0xFFFF60; 5]);
    let (cv, ci) = shapes::cube([0x808080; 6]);
    render(w, h, |r, c| {
        r.set_light(Light { dir: Vec3::ZERO, ambient: ONE, diffuse: 0 });
        let small = Transform { rot: Vec3::new(0, ONE / 8, 0), scale: ONE / 3, pos: Vec3::new(ONE / 2, -ONE / 2, ONE) };
        r.draw_mesh(c, &Mesh { vertices: &cv, indices: Some(&ci) }, &small, 0, None).unwrap();
        let xf = Transform { rot: Vec3::new(ONE / 20, ONE / 12, 0), scale: ONE * 3 / 2, pos: Vec3::ZERO };
        r.draw_mesh(c, &Mesh { vertices: &pv, indices: Some(&pi) }, &xf, WIREFRAME | NO_CULL, None).unwrap();
    })
}

#[test]
fn golden_cube() {
    check("cube", &scene_cube(W, H));
}

#[test]
fn golden_sphere() {
    check("sphere", &scene_sphere(W, H));
}

#[test]
fn golden_torus() {
    check("torus", &scene_torus(W, H));
}

#[test]
fn golden_textured_cube() {
    check("textured_cube", &scene_textured_cube(W, H));
}

#[test]
fn golden_floor() {
    check("floor", &scene_floor(W, H));
}

#[test]
fn golden_intersect() {
    check("intersect", &scene_intersect(W, H));
}

#[test]
fn golden_wire() {
    check("wire", &scene_wire(W, H));
}

type Scene = fn(usize, usize) -> Bitmap;

/// Milliseconds per frame of the scenes at 640x480 (informational; run in release).
#[test]
#[ignore]
fn speed() {
    let (w, h) = (640, 480);
    let scenes: [(&str, Scene); 6] = [
        ("cube, flat (12 triangles)", scene_cube),
        ("sphere, smooth (484)", scene_sphere),
        ("torus, flat (600)", scene_torus),
        ("cube, textured", scene_textured_cube),
        ("floor, textured, clipped", scene_floor),
        ("pyramid wireframe + cube", scene_wire),
    ];
    for (name, f) in scenes {
        let n = 60;
        let start = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(f(w, h));
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
        // the clear and the allocation alone, for comparison
        let start = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(render(w, h, |_, _| {}));
        }
        let base = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
        std::println!("{name:28} {ms:6.2} ms/frame ({base:.2} of it clearing)");
    }
    // writes the 640x480 pictures for a look
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("golden-actual");
    std::fs::create_dir_all(&out).unwrap();
    for (name, f) in [("big_cube", scene_cube as Scene), ("big_floor", scene_floor), ("big_textured_cube", scene_textured_cube)] {
        let b = f(w, h);
        std::fs::write(out.join(format!("{name}.bmp")), bmp_bytes(b.pixels(), w, h)).unwrap();
    }
}
