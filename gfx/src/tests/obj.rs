//! The `.obj` parser: the subset, every error with its line number, limits, memory accounting
//! (measured with a counting allocator, which also makes allocations fail on purpose), the sample
//! models in `gfx/models/`, and random input.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;

use super::{Buf, Lcg};
use crate::fixed::ONE;
use crate::g3d::{Renderer, Transform, SMOOTH, WIREFRAME};
use crate::obj::{number, parse, scan, Decimal, Error, Model, What, MAX_TRIANGLES, PART_VERTICES};
use crate::Vec3;

// ---- a counting allocator (per thread, so parallel tests don't disturb each other) ----

struct Counting;

std::thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static LIMIT: Cell<isize> = const { Cell::new(isize::MAX) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let ok = LIVE
            .try_with(|live| {
                let n = live.get().saturating_add(l.size() as isize);
                if n > LIMIT.with(|c| c.get()) {
                    return false;
                }
                live.set(n);
                PEAK.with(|p| p.set(p.get().max(n)));
                true
            })
            .unwrap_or(true);
        if ok {
            unsafe { System.alloc(l) }
        } else {
            core::ptr::null_mut()
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let _ = LIVE.try_with(|live| live.set(live.get() - l.size() as isize));
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Runs `f` and returns its result and the most bytes it had allocated at once; allocations past
/// `limit` bytes fail.
fn measure<T>(limit: usize, f: impl FnOnce() -> T) -> (T, usize) {
    LIVE.with(|c| c.set(0));
    PEAK.with(|c| c.set(0));
    LIMIT.with(|c| c.set(limit.min(isize::MAX as usize) as isize));
    let r = f();
    LIMIT.with(|c| c.set(isize::MAX));
    (r, PEAK.with(|c| c.get()).max(0) as usize)
}

// ---- helpers ----

#[track_caller]
fn ok(src: &str) -> Model {
    match parse(src.as_bytes(), usize::MAX) {
        Ok(m) => m,
        Err(e) => panic!("{e}"),
    }
}

#[track_caller]
fn err(src: &str) -> String {
    match parse(src.as_bytes(), usize::MAX) {
        Ok(_) => panic!("parsed"),
        Err(e) => format!("{e}"),
    }
}

/// Every triangle as three mesh vertices, all parts together.
fn triangles(m: &Model) -> Vec<[crate::g3d::Vertex; 3]> {
    let mut out = Vec::new();
    for i in 0..m.parts() {
        let mesh = m.mesh(i).unwrap();
        for t in mesh.indices.unwrap().chunks_exact(3) {
            out.push([0, 1, 2].map(|k| mesh.vertices[t[k] as usize]));
        }
    }
    out
}

/// The invariants every parsed model keeps.
#[track_caller]
fn check(m: &Model) {
    let mut tris = 0;
    let mut verts = 0;
    for i in 0..m.parts() {
        let mesh = m.mesh(i).unwrap();
        let n = mesh.vertices.len();
        assert!(n <= PART_VERTICES);
        let ind = mesh.indices.unwrap();
        assert_eq!(ind.len() % 3, 0);
        assert!(ind.iter().all(|&k| (k as usize) < n));
        tris += ind.len() / 3;
        verts += n;
    }
    assert!(m.mesh(m.parts()).is_none());
    assert_eq!(tris, m.info().triangles);
    assert_eq!(verts, m.vertices().len());
    let half = ONE / 2;
    for v in m.vertices() {
        for c in [v.pos.x, v.pos.y, v.pos.z] {
            assert!((-half..=half).contains(&c), "{c}");
        }
        let n = v.normal;
        let len2 = n.x as i64 * n.x as i64 + n.y as i64 * n.y as i64 + n.z as i64 * n.z as i64;
        let one2 = (ONE as i64) * (ONE as i64);
        assert!(len2 == 0 || (len2 - one2).abs() < one2 / 1000, "normal {n:?}");
        assert!(v.rgb <= 0xFF_FFFF);
    }
}

// ---- numbers ----

#[test]
fn numbers() {
    let n = |s: &str| number(s.as_bytes());
    let one = 1i64 << 32;
    assert_eq!(n("1"), Some(one));
    assert_eq!(n("-1.5"), Some(-3 * one / 2));
    assert_eq!(n(".5"), Some(one / 2));
    assert_eq!(n("2."), Some(2 * one));
    assert_eq!(n("+0.25"), Some(one / 4));
    assert_eq!(n("-0"), Some(0));
    assert_eq!(n("0007.000"), Some(7 * one));
    assert_eq!(n("1e3"), Some(1000 * one));
    assert_eq!(n("1.5E+1"), Some(15 * one));
    assert_eq!(n("1E-3"), Some(4_294_967)); // 4294967.296
    assert_eq!(n("0.1"), Some(429_496_730)); // 429496729.6
    assert_eq!(n("-0.1"), Some(-429_496_730));
    assert_eq!(n("250e-2"), Some(5 * one / 2));
    assert_eq!(n("0.00000000000000000000000000000000000000000001"), Some(0));
    assert_eq!(n("1e-400"), Some(0));
    assert_eq!(n("1e-99999999999999999999"), Some(0));
    assert_eq!(n("1e9"), Some(1_000_000_000 * one));
    assert_eq!(n("2147483647.9"), Some(2_147_483_647 * one + (one * 9 + 5) / 10));
    // more digits than are kept
    let v = n("123456789012345678901234567890e-25").unwrap();
    assert!((v - (12_345.678_901_234_567 * one as f64) as i64).abs() < 64);
    // too big
    for s in ["2147483648", "-2147483648", "1e10", "3e9", "1e999", "1e99999999999999999999", "99999999999999999999999"] {
        assert_eq!(n(s), None, "{s}");
    }
    // malformed
    for s in ["", "-", "+", ".", "-.", "e5", ".e1", "1e", "1e+", "1e-", "1.2.3", "1x", "nan", "inf", "0x10", "1,5", "--1", "+-1", "1 ", "1e5.5", "\u{0}"] {
        assert_eq!(n(s), None, "{s:?}");
    }
}

#[test]
fn decimal_display() {
    let one = 1i64 << 32;
    let d = |v: i64| format!("{}", Decimal(v));
    assert_eq!(d(0), "0");
    assert_eq!(d(12 * one), "12");
    assert_eq!(d(-5 * one / 4), "-1.25");
    assert_eq!(d(one / 3), "0.333");
    assert_eq!(d(2 * one / 3), "0.667");
    assert_eq!(d(-one / 10_000), "0");
    assert_eq!(d(one / 10), "0.1");
    assert_eq!(d(i64::MIN), "-2147483648");
    assert_eq!(d(i64::MAX), "2147483648");
}

// ---- the subset ----

const TRIANGLE: &str = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

#[test]
fn comments_and_ignored_lines() {
    let src = "# a comment\n\
               mtllib things.mtl\n\
               o thing\n\
               g group one\n\
               \n\
               v 0 0 0 # after a statement\n\
               v 1 0 0\n\
               \t  \n\
               v 0 1 0\n\
               vt 0.5 0.5\n\
               vt anything at all\n\
               s off\n\
               s 1\n\
               usemtl red\n\
               l 1 2\n\
               p 1\n\
               #f 9 9 9\n\
               f 1 2 3\n\
               # the end";
    let m = ok(src);
    check(&m);
    let i = *m.info();
    assert_eq!((i.lines, i.vertices, i.normals, i.tex_coords, i.faces, i.triangles), (19, 3, 0, 2, 1, 1));
    assert!(!m.has_normals() && !m.has_colors());
    assert_eq!(triangles(&m), triangles(&ok(TRIANGLE)));
}

#[test]
fn vertex_forms_and_colours() {
    // 4 values: the weight is ignored
    assert_eq!(triangles(&ok("v 0 0 0 1\nv 1 0 0 0.5\nv 0 1 0 2\nf 1 2 3")), triangles(&ok(TRIANGLE)));
    // r g b, with and without a weight; clamped to 0..1 and rounded
    let m = ok("v 0 0 0 1 0 0\nv 1 0 0 1 0 1 0\nv 0 1 0 0.5 1.5 -1\nf 1 2 3");
    assert!(m.has_colors());
    let t = triangles(&m)[0];
    assert_eq!([t[0].rgb, t[1].rgb, t[2].rgb], [0xFF0000, 0x00FF00, 0x80FF00]);
    // colours are used only when every vertex has them
    let mut m = ok("v 0 0 0 1 0 0\nv 1 0 0\nv 0 1 0 0 0 1\nf 1 2 3");
    assert!(!m.has_colors());
    assert!(m.vertices().iter().all(|v| v.rgb == crate::obj::DEFAULT_RGB));
    m.set_color(0x123456);
    assert!(m.vertices().iter().all(|v| v.rgb == 0x123456));
    let mut c = ok("v 0 0 0 1 0 0\nv 1 0 0 1 0 0\nv 0 1 0 1 0 0\nf 1 2 3");
    c.set_color(0x123456);
    assert!(c.vertices().iter().all(|v| v.rgb == 0xFF0000));
    // 5 or 8 numbers are not a vertex
    assert_eq!(err("v 1 2 3 4 5\n"), "line 1: not a valid .obj line");
    assert_eq!(err("v 1 2 3 4 5 6 7 8\n"), "line 1: not a valid .obj line");
}

#[test]
fn corner_forms_and_relative_indices() {
    let want = triangles(&ok(TRIANGLE));
    let pos = |m: &Model| triangles(m).iter().map(|t| t.map(|v| v.pos)).collect::<Vec<_>>();
    let base = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nvn 0 0 1\n";
    for f in [
        "f 1 2 3",
        "f 1/1 2/2 3/3",
        "f 1//1 2//1 3//1",
        "f 1/1/1 2/2/1 3/3/1",
        "f -3 -2 -1",
        "f -3/-3 -2/-2 -1/-1",
        "f -3//-1 -2//-1 -1//-1",
        "f -3/-3/-1 -2/-2/-1 -1/-1/-1",
        "f 1/1/1 -2 3//-1",
        "f +1 +2 +3",
        "f 1/ 2/ 3/",
    ] {
        let m = ok(&format!("{base}{f}\n"));
        check(&m);
        assert_eq!(pos(&m), want.iter().map(|t| t.map(|v| v.pos)).collect::<Vec<_>>(), "{f}");
    }
    // relative indices count from the line they are on
    let m = ok("v 0 0 0\nf -1 -1 -1\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n");
    assert_eq!(m.info().triangles, 2);
    assert_eq!(pos(&m)[1], want[0].map(|v| v.pos));
    // positive indices may point forward
    let m = ok("f 1 2 3\nv 0 0 0\nv 1 0 0\nv 0 1 0\n");
    assert_eq!(pos(&m), pos(&ok(TRIANGLE)));
}

#[test]
fn polygons_become_fans() {
    let pts = "v 0 0 0\nv 2 0 0\nv 3 1 0\nv 1 3 0\nv -1 1 0\nv -1 0 0\n";
    for (f, n) in [("f 1 2 3", 1), ("f 1 2 3 4", 2), ("f 1 2 3 4 5", 3), ("f 1 2 3 4 5 6", 4)] {
        let m = ok(&format!("{pts}{f}"));
        check(&m);
        assert_eq!(m.info().triangles, n);
        assert_eq!(m.info().corners, n + 2);
    }
    // the fan: (0 1 2) (0 2 3) (0 3 4)
    let m = ok(&format!("{pts}f 1 2 3 4 5"));
    let mesh = m.mesh(0).unwrap();
    let p = |k: u32| mesh.vertices[k as usize].pos;
    let ind = mesh.indices.unwrap();
    let corner = |k: usize| p(ind[k]);
    let src = triangles(&ok(&format!("{pts}f 1 2 3\nf 1 3 4\nf 1 4 5")));
    for (t, s) in src.iter().enumerate() {
        for (k, v) in s.iter().enumerate() {
            assert_eq!(corner(3 * t + k), v.pos);
        }
    }
}

#[test]
fn line_ends_and_spacing() {
    let lf = "o x\nv 0 0 0\nv 1 0 0\nv 0 1 0\nv 1 1 0\nf 1 2 4 3\n";
    let want = triangles(&ok(lf));
    for src in [
        lf.replace('\n', "\r\n"),
        lf.replace('\n', "\r"),
        lf.trim_end().into(),
        lf.replace('\n', "\r\n").trim_end().into(),
        format!("\u{FEFF}{lf}"),
        lf.replace(' ', " \t "),
        lf.replace('\n', "   \n"),
        lf.replace("\nv", "\n  v"),
    ] {
        let m = ok(&src);
        assert_eq!(triangles(&m), want, "{src:?}");
        assert_eq!(m.info().lines, 6, "{src:?}");
    }
    // line numbers with CRLF and CR
    assert_eq!(err("v 0 0 0\r\nv 0 0 0\r\nv 0 x 0\r\n"), "line 3: bad number");
    assert_eq!(err("v 0 0 0\rv 0 0 0\rv 0 x 0\r"), "line 3: bad number");
    assert_eq!(err("\r\n\r\n\n\rq\n"), "line 5: not a valid .obj line");
}

// ---- errors ----

#[test]
fn spec_messages() {
    // `model: x.obj: face on line 40 uses vertex 9000 but there are only 8`
    let mut src = String::new();
    for k in 0..8 {
        src += &format!("v {} {} {}\n", k & 1, (k >> 1) & 1, k >> 2);
    }
    while src.lines().count() < 39 {
        src += "# filler\n";
    }
    src += "f 1 2 9000\n";
    assert_eq!(err(&src), "face on line 40 uses vertex 9000 but there are only 8");
    assert_eq!(err("v 0 0 0\nv 1 0 0\n\n\n\n\n\n\n\n\n\nv 0 1e999 0\n"), "line 12: bad number");
    assert_eq!(err("v 0 0 0\n"), "no faces found");
    assert_eq!(err(""), "no faces found");
    assert_eq!(
        format!("{}", Error::TooManyTriangles { count: 4_000_001 }),
        "4000001 triangles is too many (at most 4000000)"
    );
    assert_eq!(format!("{}", Error::NoMemory { needed: 5 }), "not enough memory");
}

#[test]
fn every_error_names_its_line() {
    let cases: &[(&str, &str)] = &[
        ("v 1 2\n", "line 1: not a valid .obj line"),
        ("v 1 2 3\nvn 1 2\n", "line 2: not a valid .obj line"),
        ("vn 1 2 3 4\n", "line 1: not a valid .obj line"),
        ("vn 1 2 x\n", "line 1: bad number"),
        ("v 1 2 3\nv 1 2 3\nf 1 2\n", "line 3: not a valid .obj line"),
        ("v 1 2 3\nf\n", "line 2: not a valid .obj line"),
        ("f 1/2/3/4 1 1\n", "line 1: not a valid .obj line"),
        ("f /1 1 1\n", "line 1: not a valid .obj line"),
        ("f //1 1 1\n", "line 1: not a valid .obj line"),
        ("f 1 2 x\n", "line 1: bad number"),
        ("f 1 2 3.5\n", "line 1: bad number"),
        ("f 1 2 3/x\n", "line 1: bad number"),
        ("f 1 2 3//-\n", "line 1: bad number"),
        ("cstype bezier\n", "line 1: not a valid .obj line"),
        ("v 1 2 3\nV 1 2 3\n", "line 2: not a valid .obj line"),
        ("vp 0.5\n", "line 1: not a valid .obj line"),
        ("BM\u{0}\u{1}binary\n", "line 1: not a valid .obj line"),
        ("v 0 0 0\nv 0 0 0\nv 0 0 0\nf 1 2 0\n", "face on line 4 uses vertex 0 but there are only 3"),
        ("v 0 0 0\nv 0 0 0\nf -1 -2 -3\nv 0 0 0\n", "face on line 3 uses vertex -3 but there are only 2"),
        ("f -1 -2 -3\nv 0 0 0\n", "face on line 1 uses vertex -1 but there are none"),
        ("v 0 0 0\nf 1 1 2\n", "face on line 2 uses vertex 2 but there is only 1"),
        ("v 0 0 0\nvn 0 0 1\nf 1//1 1//2 1//1\n", "face on line 3 uses normal 2 but there is only 1"),
        ("v 0 0 0\nf 1/1 1/1 1/1\n", "face on line 2 uses texture coordinate 1 but there are none"),
        ("v 0 0 0\nvt 0 0\nf 1/-2 1 1\n", "face on line 3 uses texture coordinate -2 but there is only 1"),
        ("v 0 0 0\nf 1 1 99999999999999999999999\n", "line 2: bad number"),
        ("v 0 0 0\nf 1 1 -99999999999999999999999\n", "line 2: bad number"),
        ("v 0 0 0
f 1 1 99999999999999999999
", "line 2: bad number"),
        ("v 0 0 0
f 1/99999999999999999999 1 1
", "line 2: bad number"),
        ("v 0 0 0
f 1//99999999999999999999 1 1
", "line 2: bad number"),
        ("v 0 0 0
f 1 1 9223372036854775808
", "line 2: bad number"),
        ("v 0 0 0
f 1 1 9223372036854775807
", "face on line 2 uses vertex 9223372036854775807 but there is only 1"),
    ];
    for (src, want) in cases {
        assert_eq!(err(src), *want, "{src:?}");
    }
    // the first error in the file wins, scanning stops there
    assert_eq!(err("v 0 0 0\nbad\nv x 0 0\n"), "line 2: not a valid .obj line");
}

/// A grid of `w` by `h` quads (so `2wh` triangles) in the xz plane.
fn grid(w: usize, h: usize) -> String {
    let mut s = String::with_capacity(32 * (w + 1) * (h + 1));
    for z in 0..=h {
        for x in 0..=w {
            s += &format!("v {x} 0 {z}\n");
        }
    }
    for z in 0..h {
        for x in 0..w {
            let a = z * (w + 1) + x + 1;
            let b = a + w + 1;
            s += &format!("f {a} {b} {} {}\n", b + 1, a + 1);
        }
    }
    s
}

#[test]
fn hundred_thousand_triangles() {
    let src = grid(250, 200);
    let m = ok(&src);
    check(&m);
    assert_eq!(m.info().triangles, 100_000);
    assert_eq!(m.info().vertices, 251 * 201);
    assert_eq!((m.parts(), m.vertices().len()), (1, 251 * 201));
    // more triangles than the limit: one face with MAX_TRIANGLES + 2 corners, on top of one
    let corners = MAX_TRIANGLES + 2;
    let face: Vec<&str> = (0..corners).map(|i| ["1", "2", "3"][i % 3]).collect();
    let more = format!("{TRIANGLE}f {}\n", face.join(" "));
    let expect = format!("{} triangles is too many (at most {MAX_TRIANGLES})", MAX_TRIANGLES + 1);
    assert_eq!(err(&more), expect);
    let mut buf = Buf::new(64, 48, 64);
    let mut r = Renderer::new();
    let xf = Transform { rot: Vec3::new(ONE / 10, 0, 0), ..Transform::IDENTITY };
    assert!(m.draw(&mut r, &mut buf.canvas(), &xf, SMOOTH).unwrap() > 0);
}

#[test]
fn too_many_vertices_and_normals() {
    let mut src = String::from(TRIANGLE);
    let max = crate::obj::MAX_POINTS;
    src += &"v 0 0 0\n".repeat(max - 2);
    assert_eq!(err(&src), format!("{} vertices is too many (at most {max})", max + 1));
    let src = format!("{TRIANGLE}{}", "vn 0 0 1\n".repeat(max + 1));
    assert_eq!(err(&src), format!("{} normals is too many (at most {max})", max + 1));
    assert!(matches!(scan(src.as_bytes()), Err(Error::TooMany { what: What::Normal, count }) if count == max + 1));
}

#[test]
fn models_bigger_than_one_part() {
    // a triangle soup: 30,000 triangles, each with its own 3 vertices and a face normal
    let mut src = String::new();
    for t in 0..30_000 {
        let (x, z) = (t % 200, t / 200);
        src += &format!("v {x} 0 {z}\nv {x}.5 0 {z}\nv {x} 0 {z}.5\nvn 0 1 0\nf -3//-1 -1//-1 -2//-1\n");
    }
    let m = ok(&src);
    check(&m);
    assert_eq!(m.parts(), 2);
    assert_eq!(m.vertices().len(), 90_000);
    assert!(m.vertices().iter().all(|v| v.normal == Vec3::new(0, ONE, 0)));
    // the same thing flat-shaded the way exporters write it: one normal per face, shared positions
    let g = grid(120, 120);
    let mut flat = String::new();
    let mut faces = 0;
    for line in g.lines() {
        if let Some(rest) = line.strip_prefix("f ") {
            faces += 1;
            flat += &format!("vn 0 {} 0\nf {}\n", faces, rest.split(' ').map(|c| format!("{c}//{faces}")).collect::<Vec<_>>().join(" "));
        } else {
            flat += line;
            flat += "\n";
        }
    }
    let m = ok(&flat);
    check(&m);
    assert_eq!(m.info().triangles, 2 * 120 * 120);
    assert_eq!(m.vertices().len(), 4 * 120 * 120);
    assert_eq!(m.parts(), 1);
    let mut buf = Buf::new(32, 24, 32);
    let xf = Transform { rot: Vec3::new(ONE / 8, 0, 0), ..Transform::IDENTITY };
    let (a, b) = {
        let soup = ok(&src);
        (soup.draw(&mut Renderer::new(), &mut buf.canvas(), &xf, 0).unwrap(), soup.info().triangles)
    };
    assert!(a > 0 && a as usize <= b);
}

// ---- geometry ----

#[test]
fn centred_and_scaled_to_a_unit_cube() {
    let m = ok("v 2 2 2\nv 6 2 2\nv 6 4 2\nv 2 4 3\nv 1000 1000 1000\nf 1 2 3 4\n");
    let one = 1i64 << 32;
    assert_eq!(m.bounds(), ([2 * one, 2 * one, 2 * one], [6 * one, 4 * one, 3 * one]));
    let half = ONE / 2;
    let p: Vec<Vec3> = triangles(&m).iter().flat_map(|t| t.map(|v| v.pos)).collect();
    assert!(p.contains(&Vec3::new(-half, -half / 2, -half / 4)));
    assert!(p.contains(&Vec3::new(half, half / 2, -half / 4)));
    assert!(p.contains(&Vec3::new(-half, half / 2, half / 4)));
    // a point: everything at the centre, nothing to draw, no panic
    let m = ok("v 5 5 5\nf 1 1 1\n");
    check(&m);
    assert!(m.vertices().iter().all(|v| v.pos == Vec3::ZERO));
    // the full range of numbers
    let m = ok("v -2147483647.99 0 0\nv 2147483647.99 0 0\nv 0 1e-9 0\nf 1 2 3\n");
    check(&m);
}

#[test]
fn normals_read_or_computed() {
    // the cube without normals: each corner gets the average of its three faces
    let m = ok(core::str::from_utf8(include_bytes!("../../models/cube.obj")).unwrap());
    let d = (ONE as f64 / 3f64.sqrt()).round() as i32;
    for v in m.vertices() {
        let s = |c: i32| if c > 0 { 1 } else { -1 };
        let want = Vec3::new(s(v.pos.x) * d, s(v.pos.y) * d, s(v.pos.z) * d);
        for (a, b) in [(v.normal.x, want.x), (v.normal.y, want.y), (v.normal.z, want.z)] {
            assert!((a - b).abs() <= 2, "{:?} {:?}", v.normal, want);
        }
    }
    // given normals are made unit length; a zero one stays zero
    let m = ok("v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 5\nvn 0 0 0\nf 1//1 2//1 3//2\n");
    assert!(m.has_normals());
    let t = triangles(&m)[0];
    assert_eq!((t[0].normal, t[2].normal), (Vec3::new(0, 0, ONE), Vec3::ZERO));
    // mixed: corners without one get the computed normal (this triangle faces +z)
    let m = ok("v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 1 0 0\nf 1//1 2 3\n");
    let t = triangles(&m)[0];
    assert_eq!((t[0].normal, t[1].normal), (Vec3::new(ONE, 0, 0), Vec3::new(0, 0, ONE)));
    // a quad's diagonal vertices are shared by both of its triangles
    let m = ok("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n");
    assert_eq!(m.vertices().len(), 4);
}

// ---- memory ----

#[test]
fn memory_bound_holds() {
    let files: Vec<String> = [
        include_str!("../../models/cube.obj"),
        include_str!("../../models/sphere.obj"),
        include_str!("../../models/torus.obj"),
        include_str!("../../models/ship.obj"),
    ]
    .iter()
    .map(|s| String::from(*s))
    .chain([grid(40, 30), TRIANGLE.into()])
    .collect();
    for src in &files {
        let info = scan(src.as_bytes()).unwrap();
        let (m, peak) = measure(usize::MAX, || {
            let m = parse(src.as_bytes(), usize::MAX).unwrap();
            let mut r = Renderer::new();
            let mut buf = [0u32; 1];
            let mut c = crate::Canvas::new(&mut buf, 1, 1, 1).unwrap();
            m.draw(&mut r, &mut c, &Transform::IDENTITY, SMOOTH).unwrap();
            (m, r)
        });
        // + 4 bytes of depth buffer for the 1x1 canvas
        assert!(peak <= info.memory() + 4, "peak {peak} > {}", info.memory());
        assert!(m.0.memory() <= info.memory());
        // a budget below the count refuses before allocating anything
        let (r, peak) = measure(usize::MAX, || parse(src.as_bytes(), info.memory() - 1).map(|_| ()));
        assert_eq!(r, Err(Error::NoMemory { needed: info.memory() }));
        assert_eq!(peak, 0);
    }
}

#[test]
fn failed_allocations_are_errors() {
    for src in [include_str!("../../models/ship.obj"), include_str!("../../models/sphere.obj")] {
        let info = scan(src.as_bytes()).unwrap();
        let (_, full) = measure(usize::MAX, || parse(src.as_bytes(), usize::MAX).map(|_| ()));
        let mut refused = 0;
        for limit in (0..=full).step_by((full / 300).max(1)) {
            let (r, _) = measure(limit, || parse(src.as_bytes(), usize::MAX).map(|m| m.vertices().len()));
            match r {
                Ok(_) => {}
                Err(e) => {
                    assert_eq!(e, Error::NoMemory { needed: info.memory() });
                    refused += 1;
                }
            }
        }
        assert!(refused > 250);
    }
}

// ---- the sample models ----

type Point = (i32, i32, i32);

/// Checks a model is closed (every edge used once each way) and its faces point outward (positive
/// volume), by the positions of its triangles.
#[track_caller]
fn closed_and_outward(m: &Model) {
    let tris = triangles(m);
    let mut edges: HashMap<(Point, Point), i32> = HashMap::new();
    let key = |v: Vec3| (v.x, v.y, v.z);
    let mut volume: i128 = 0;
    for t in &tris {
        for k in 0..3 {
            *edges.entry((key(t[k].pos), key(t[(k + 1) % 3].pos))).or_default() += 1;
        }
        let [a, b, c] = t.map(|v| [v.pos.x as i128, v.pos.y as i128, v.pos.z as i128]);
        volume += a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0]);
    }
    for (&(a, b), &n) in &edges {
        assert_eq!(n, 1, "edge {a:?} {b:?} used {n} times");
        assert_eq!(edges.get(&(b, a)), Some(&1), "edge {a:?} {b:?} has no twin");
    }
    assert!(volume > 0);
}

#[test]
fn sample_models() {
    let cube = ok(include_str!("../../models/cube.obj"));
    let sphere = ok(include_str!("../../models/sphere.obj"));
    let torus = ok(include_str!("../../models/torus.obj"));
    let ship = ok(include_str!("../../models/ship.obj"));
    let summary = |m: &Model| (m.info().vertices, m.info().triangles, m.has_normals(), m.has_colors());
    assert_eq!(summary(&cube), (8, 12, false, false));
    assert_eq!(summary(&sphere), (164, 324, true, false));
    assert_eq!(summary(&torus), (200, 400, true, false));
    assert!(ship.has_colors() && !ship.has_normals());
    assert!(ship.info().triangles > 60 && ship.info().triangles < 200);
    for m in [&cube, &sphere, &torus, &ship] {
        check(m);
        closed_and_outward(m);
        let mut buf = Buf::new(48, 36, 48);
        let mut r = Renderer::new();
        r.set_camera(crate::g3d::Camera { pos: Vec3::new(0, 0, ONE * 3 / 2), ..crate::g3d::Camera::DEFAULT });
        let xf = Transform { rot: Vec3::new(ONE / 12, ONE / 9, 0), ..Transform::IDENTITY };
        let drawn = m.draw(&mut r, &mut buf.canvas(), &xf, SMOOTH).unwrap();
        // about half the triangles face the camera
        assert!(drawn as usize >= m.info().triangles / 3, "{drawn}");
        let lit = buf.v.iter().filter(|&&p| p != 0).count();
        assert!(lit > 50, "{lit} pixels, {drawn} triangles of {}", m.info().triangles);
    }
    // the ship's faces use relative indices and 4, 5 and 6 corners
    let text = include_str!("../../models/ship.obj");
    let corners: Vec<usize> = text.lines().filter_map(|l| l.strip_prefix("f ")).map(|f| f.split(' ').count()).collect();
    assert!([3, 4, 5, 6].iter().all(|k| corners.contains(k)));
    assert!(text.lines().filter(|l| l.starts_with("f ")).all(|l| l[2..].starts_with('-')));
}

/// Pictures of the samples for a look by eye: `cargo test -- --ignored previews`, written to
/// `target/obj-previews/*.ppm`.
#[test]
#[ignore]
fn previews() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/obj-previews");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, src) in [
        ("cube", include_str!("../../models/cube.obj")),
        ("sphere", include_str!("../../models/sphere.obj")),
        ("torus", include_str!("../../models/torus.obj")),
        ("ship", include_str!("../../models/ship.obj")),
    ] {
        let mut m = ok(src);
        m.set_color(0x3A7BD5);
        for (mode, flags) in [("solid", if m.has_normals() { SMOOTH } else { 0 }), ("wire", WIREFRAME)] {
            let (w, h) = (320, 240);
            let mut buf = Buf::new(w, h, w);
            buf.v.fill(0x202830);
            let mut r = Renderer::new();
            r.set_camera(crate::g3d::Camera { pos: Vec3::new(0, ONE * 3 / 4, ONE * 3 / 2), ..crate::g3d::Camera::DEFAULT });
            let xf = Transform { rot: Vec3::new(0, ONE * 3 / 8, 0), ..Transform::IDENTITY };
            m.draw(&mut r, &mut buf.canvas(), &xf, flags).unwrap();
            let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
            for p in &buf.v {
                ppm.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
            }
            std::fs::write(dir.join(format!("{name}-{mode}.ppm")), ppm).unwrap();
        }
    }
}

// ---- random input ----

const WORDS: &[&str] = &[
    "v", "vn", "vt", "f", "o", "g", "s", "l", "p", "#", "usemtl", "mtllib", "x", "1", "2", "3", "4", "-1", "-2", "-4", "0",
    "0.5", "-.25", "1e3", "1e-3", "3e9", "1e999", "2147483647.5", "99999999999999999999999", "-0", "+7", "1/1", "1//1",
    "1/1/1", "-1//-1", "2/2/2", "-1/-1/-1", "/", "//", "1//", "nan", "\t", " ", " ", " ", "\r", "\n", "\n", "\r\n",
    "\u{FEFF}", "\u{0}", "\u{e9}", "1e", ".", "5.", "1.5e+2",
];

#[test]
fn random_input_never_panics() {
    // Runs in a debug build, so arithmetic overflow fails the test too.
    let mut rng = Lcg(33);
    let samples = [
        include_str!("../../models/cube.obj"),
        include_str!("../../models/ship.obj"),
        include_str!("../../models/torus.obj"),
    ];
    let mut parsed = 0;
    for round in 0..6000 {
        let src: Vec<u8> = match round % 4 {
            // a well-formed file of random shape, sometimes with one thing wrong
            3 => {
                let mut s = String::new();
                let (nv, nn, nt) = (rng.range(1, 12), rng.range(0, 4), rng.range(0, 3));
                let num = |rng: &mut Lcg| match rng.next() % 6 {
                    0 => format!("{}e{}", rng.range(-99, 99), rng.range(-12, 6)),
                    1 => format!("{}", rng.wild(1 << 30)),
                    _ => format!("{}.{:03}", rng.range(-20, 20), rng.range(0, 999)),
                };
                let colors = rng.next().is_multiple_of(3);
                let (mut dv, mut dn, mut dt) = (0, 0, 0);
                for _ in 0..rng.range(1, 40) {
                    match rng.next() % 6 {
                        0 | 1 if dv < nv => {
                            dv += 1;
                            s += &format!("v {} {} {}", num(&mut rng), num(&mut rng), num(&mut rng));
                            if colors {
                                s += &format!(" {} {} {}", num(&mut rng), num(&mut rng), num(&mut rng));
                            }
                        }
                        2 if dn < nn => {
                            dn += 1;
                            s += &format!("vn {} {} {}", num(&mut rng), num(&mut rng), num(&mut rng));
                        }
                        3 if dt < nt => {
                            dt += 1;
                            s += "vt 0.5 0.5";
                        }
                        4 if dv > 0 => {
                            s += "f";
                            let form = rng.next() % 4;
                            for _ in 0..rng.range(3, 7) {
                                let idx = |rng: &mut Lcg, n: i32| {
                                    let i = rng.range(1, n);
                                    if rng.next().is_multiple_of(2) { format!("{i}") } else { format!("-{}", n + 1 - i) }
                                };
                                s += " ";
                                s += &idx(&mut rng, dv);
                                match form {
                                    1 if dt > 0 => s += &format!("/{}", idx(&mut rng, dt)),
                                    2 if dn > 0 => s += &format!("//{}", idx(&mut rng, dn)),
                                    3 if dn > 0 && dt > 0 => s += &format!("/{}/{}", idx(&mut rng, dt), idx(&mut rng, dn)),
                                    _ => {}
                                }
                            }
                        }
                        _ => s += ["# note", "o thing", "s 1", "", "usemtl x", "g a b"][rng.range(0, 5) as usize],
                    }
                    s += ["\n", "\r\n", "\n", "\r"][rng.range(0, 3) as usize];
                }
                let mut b = s.into_bytes();
                if rng.next().is_multiple_of(4) && !b.is_empty() {
                    let at = rng.range(0, b.len() as i32 - 1) as usize;
                    b[at] = b"x9-/ .\n"[rng.range(0, 6) as usize];
                }
                b
            }
            // lines of plausible words
            0 => {
                let mut s = String::new();
                for _ in 0..rng.range(0, 30) {
                    let head = ["v", "v", "vn", "f", "f", "vt", "#", "o"][rng.range(0, 7) as usize];
                    s += head;
                    for _ in 0..rng.range(0, 8) {
                        s += " ";
                        s += WORDS[rng.range(0, WORDS.len() as i32 - 1) as usize];
                    }
                    s += ["\n", "\r\n", "\r", ""][rng.range(0, 3) as usize];
                }
                s.into_bytes()
            }
            // random bytes, mostly from the characters a file is made of
            1 => (0..rng.range(0, 300))
                .map(|_| if rng.next().is_multiple_of(4) { rng.next() as u8 } else { b"vf 0123456789-./e\n#"[rng.range(0, 18) as usize] })
                .collect(),
            // a sample with a few bytes changed, cut or repeated
            _ => {
                let mut s = samples[rng.range(0, 2) as usize].as_bytes().to_vec();
                for _ in 0..rng.range(1, 6) {
                    let at = rng.range(0, s.len() as i32 - 1) as usize;
                    match rng.next() % 4 {
                        0 => s[at] = rng.next() as u8,
                        1 => s.truncate(at),
                        2 => {
                            let end = (at + rng.range(0, 40) as usize).min(s.len());
                            let piece = s[at..end].to_vec();
                            s.splice(at..at, piece);
                        }
                        _ => s.insert(at, b"-/ \n9."[rng.range(0, 5) as usize]),
                    }
                    if s.is_empty() {
                        break;
                    }
                }
                s
            }
        };
        let info = scan(&src);
        let (res, peak) = measure(usize::MAX, || parse(&src, usize::MAX));
        match res {
            Ok(m) => {
                parsed += 1;
                check(&m);
                assert_eq!(Ok(*m.info()), info);
                assert!(peak <= m.info().memory(), "round {round}: peak {peak} > {}", m.info().memory());
                let mut buf = Buf::new(16, 12, 17);
                let xf = Transform { rot: Vec3::new(rng.wild(ONE), rng.wild(ONE), 0), ..Transform::IDENTITY };
                m.draw(&mut Renderer::new(), &mut buf.canvas(), &xf, rng.next() & 15).unwrap();
                assert!(buf.padding_intact());
            }
            Err(e) => {
                // scan reports the same error, unless only the second pass can see it (indices)
                match info {
                    Err(i) => assert_eq!(i, e),
                    Ok(_) => assert!(matches!(e, Error::BadIndex { .. }), "round {round}: {e:?}"),
                }
                assert!(!format!("{e}").is_empty());
            }
        }
    }
    assert!(parsed > 1000, "only {parsed} parsed");
}
