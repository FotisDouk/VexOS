//! G3D: the software 3D renderer, all integer and 16.16 fixed point (see [`crate::fixed`]).
//!
//! A [`Renderer`] holds the camera, the light, the depth buffer and its scratch memory, and draws
//! into any [`Canvas`]:
//!
//! * **Pipeline:** object space, then the model [`Transform`] (rotation about X, then Y, then Z;
//!   a uniform scale; a position), then the look-at [`Camera`], Lambert lighting ([`Light`]: one
//!   directional light plus ambient) per face (flat) or per vertex (smooth), clipping against the
//!   near and far planes and a guard band around the screen, projection, back-face culling by the
//!   signed screen area, and the rasteriser.
//! * **Raster:** edge functions in 28.4 sub-pixels with the top-left fill rule (triangles sharing
//!   an edge never leave a gap or draw a pixel twice), a depth test `<=` against an `i32` per
//!   pixel, flat or Gouraud colour, wireframe (lines with the depth test), and textures (nearest
//!   texel, wrap or clamp) that are perspective-correct per 16-pixel span.
//! * **Coordinates:** right-handed, `y` up. A triangle is a front face when its corners run
//!   counter-clockwise as seen by the camera (the `.obj` convention); back faces are culled unless
//!   [`NO_CULL`] is set.
//!
//! Like the rest of the crate it never panics: huge or degenerate input is clamped or skipped,
//! every buffer is allocated fallibly, and the limits ([`MAX_VERTICES`], [`MAX_INDICES`],
//! [`MAX_TARGET`], [`MAX_TEXTURE`]) are checked before anything is drawn.

mod clip;
mod raster;
pub mod shapes;

use crate::canvas::{Canvas, View};
use crate::fixed::{cos, sin, unit, Vec3, ONE};
use alloc::vec::Vec;
use clip::{Cv, Poly, Proj, LIMIT};
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use raster::{Rv, UV_MAX};

pub use raster::DEPTH_MAX;

/// Flag: smooth (Gouraud) shading, lit per vertex. Without it each face has one colour.
pub const SMOOTH: u32 = 1 << 0;
/// Flag: draw the edges only (lines with the depth test).
pub const WIREFRAME: u32 = 1 << 1;
/// Flag: draw back faces too.
pub const NO_CULL: u32 = 1 << 2;
/// Flag: the vertices' `normal`s are valid (for smooth shading). Without it smooth shading
/// averages the face normals around each vertex.
pub const NORMALS: u32 = 1 << 3;

/// The most vertices in one mesh (the scratch memory is 88 bytes each: 369 MiB at most).
pub const MAX_VERTICES: usize = 4_194_304;
/// The most indices in one mesh (4,000,000 triangles).
pub const MAX_INDICES: usize = 12_000_000;
/// The largest target width or height.
pub const MAX_TARGET: usize = 16_384;
/// The largest texture width or height.
pub const MAX_TEXTURE: usize = 4_096;

/// Why a draw call drew nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The depth buffer or the scratch memory could not be allocated.
    NoMemory,
    /// More than [`MAX_VERTICES`] vertices.
    TooManyVertices,
    /// More than [`MAX_INDICES`] indices.
    TooManyIndices,
    /// An index is not below the vertex count.
    BadIndex,
    /// The canvas is wider or taller than [`MAX_TARGET`].
    TargetTooBig,
}

/// A vertex: a position, a colour, and (when the flags or a texture use them) a normal and
/// texture coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vertex {
    /// 16.16, in object space.
    pub pos: Vec3,
    /// `0x00RRGGBB`; with a texture it tints the texels (white keeps them).
    pub rgb: u32,
    /// Used with [`NORMALS`]; any length (a zero normal gets only the ambient light).
    pub normal: Vec3,
    /// Texture coordinates, 16.16: 0 is the left (top) edge of the texture, [`ONE`] the right
    /// (bottom) one. Clamped to +-256.0.
    pub u: i32,
    pub v: i32,
}

impl Vertex {
    pub const fn new(pos: Vec3, rgb: u32) -> Vertex {
        Vertex { pos, rgb, normal: Vec3::ZERO, u: 0, v: 0 }
    }
}

/// Vertices and, optionally, indices into them (three per triangle; `None` means the vertices
/// themselves are taken three at a time). A trailing one or two indices are ignored.
#[derive(Clone, Copy, Debug)]
pub struct Mesh<'a> {
    pub vertices: &'a [Vertex],
    pub indices: Option<&'a [u32]>,
}

/// Where a mesh goes: `world = rotate(scale * pos) + pos`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transform {
    /// Angles about the X, Y and Z axes (applied in that order), 16.16 turns.
    pub rot: Vec3,
    /// Uniform, 16.16. A negative scale mirrors the mesh (its faces still face outward).
    pub scale: i32,
    /// 16.16.
    pub pos: Vec3,
}

impl Transform {
    pub const IDENTITY: Transform = Transform { rot: Vec3::ZERO, scale: ONE, pos: Vec3::ZERO };
}

impl Default for Transform {
    fn default() -> Transform {
        Transform::IDENTITY
    }
}

/// A look-at camera. All 16.16; the layout of the `.vex` camera record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Camera {
    pub pos: Vec3,
    pub target: Vec3,
    /// The vertical field of view in turns, clamped to 1-179 degrees.
    pub fov: i32,
    /// The near plane's distance, at least 1/512.
    pub near: i32,
    /// The far plane's distance (clamped to beyond the near plane).
    pub far: i32,
}

impl Camera {
    /// At (0, 0, 4) looking at the origin, 60 degrees, near 0.1, far 100.
    pub const DEFAULT: Camera = Camera {
        pos: Vec3::new(0, 0, 4 * ONE),
        target: Vec3::ZERO,
        fov: ONE / 6,
        near: ONE / 10,
        far: 100 * ONE,
    };
}

impl Default for Camera {
    fn default() -> Camera {
        Camera::DEFAULT
    }
}

/// One directional light plus ambient. All 16.16; the layout of the `.vex` light record.
///
/// A surface gets `ambient + diffuse * max(0, normal . dir)` of its colour, at most all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    /// Toward the light, in world space; any length (zero: no diffuse light).
    pub dir: Vec3,
    pub ambient: i32,
    pub diffuse: i32,
}

impl Light {
    /// From the upper left, in front: dir (-1, 1, 1), ambient 0.25, diffuse 0.75.
    pub const DEFAULT: Light = Light { dir: Vec3::new(-ONE, ONE, ONE), ambient: ONE / 4, diffuse: ONE * 3 / 4 };
}

impl Default for Light {
    fn default() -> Light {
        Light::DEFAULT
    }
}

/// A picture to map on triangles: any [`View`] up to [`MAX_TEXTURE`] on each side.
#[derive(Clone, Copy, Debug)]
pub struct Texture<'a> {
    pub(crate) view: View<'a>,
    wrap: bool,
}

impl<'a> Texture<'a> {
    /// `wrap`: coordinates outside 0..1 repeat the picture; otherwise they take the edge texel.
    /// `None` for an empty or too large picture.
    pub fn new(view: View<'a>, wrap: bool) -> Option<Texture<'a>> {
        let ok = |n: usize| (1..=MAX_TEXTURE).contains(&n);
        (ok(view.width()) && ok(view.height())).then_some(Texture { view, wrap })
    }

    /// The texel at `u`, `v` in 16.16 texels.
    pub(crate) fn sample(&self, u: i64, v: i64) -> u32 {
        let fit = |t: i64, n: usize| {
            let n = n as i64;
            if (0..n).contains(&t) {
                t
            } else if self.wrap {
                t.rem_euclid(n)
            } else {
                t.clamp(0, n - 1)
            }
        };
        let x = fit(u >> 16, self.view.width());
        let y = fit(v >> 16, self.view.height());
        self.view.pixel(x as i32, y as i32).unwrap_or(0) & 0xFF_FFFF
    }
}

/// A corner for [`Renderer::draw_screen_triangle`], already on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenVertex {
    /// 28.4 sub-pixels (16 per pixel); the centre of pixel `x` is `16 * x + 8`. Clamped to
    /// +-131,072 pixels.
    pub x: i32,
    pub y: i32,
    /// `0..=DEPTH_MAX`, smaller is nearer.
    pub z: i32,
    /// Proportional to `1 / w` for perspective-correct textures (only the ratios between the
    /// corners matter); equal values (or 0) map the texture affinely.
    pub q: i32,
    /// `0x00RRGGBB`, Gouraud-interpolated; with a texture it tints the texels.
    pub rgb: u32,
    pub u: i32,
    pub v: i32,
}

/// A vertex after the transform: in view space, its outcode, and (outcode 0) on the screen.
#[derive(Clone, Copy, Debug, Default)]
struct Xv {
    p: Cv,
    oc: u8,
    r: Rv,
}

/// Runs `job(i)` for every `i` in `0..n`, perhaps on several CPUs at once, and returns when all
/// have run. Each `i` runs once, on one CPU at a time.
pub type ParallelFor = fn(usize, &(dyn Fn(usize) + Sync));

static PARALLEL: AtomicUsize = AtomicUsize::new(0);
static CPUS: AtomicUsize = AtomicUsize::new(1);

/// Lets every renderer draw big meshes on `cpus` CPUs through `run` (the vertices in parts, the
/// triangles in bands of rows: the pictures stay exactly the same). Fewer than 2 CPUs: one.
pub fn set_parallel(cpus: usize, run: ParallelFor) {
    PARALLEL.store(run as usize, Ordering::Release);
    CPUS.store(cpus, Ordering::Release);
}

fn parallel() -> Option<(usize, ParallelFor)> {
    let cpus = CPUS.load(Ordering::Acquire);
    let run = PARALLEL.load(Ordering::Acquire);
    // (`run` was stored from a `ParallelFor`.)
    (cpus > 1 && run != 0).then(|| (cpus, unsafe { core::mem::transmute::<usize, ParallelFor>(run) }))
}

/// The most bands (and vertex parts) a mesh is cut into, the fewest rows in a band, and the
/// fewest triangles and vertices worth sharing out.
const MAX_BANDS: usize = 64;
const MIN_BAND_ROWS: usize = 8;
const MIN_PARALLEL_TRIANGLES: usize = 16;
const MIN_PARALLEL_VERTICES: usize = 4096;

/// A pointer that bands and parts share: each writes only its own entries through it.
struct Shared<T>(*mut T);

unsafe impl<T> Sync for Shared<T> {}

impl<T> Shared<T> {
    fn get(&self) -> *mut T {
        self.0
    }
}

/// The scratch memory [`Renderer::draw_mesh`] keeps per mesh vertex (for memory checks such as
/// the `.obj` parser's).
pub(crate) const SCRATCH_PER_VERTEX: usize = core::mem::size_of::<Xv>();

/// The per-draw constants.
struct Ctx<'t> {
    proj: Proj,
    /// Rows: camera right, up, forward (16.16).
    basis: [[i64; 3]; 3],
    /// The light toward-direction in view space, unit 16.16.
    light: [i64; 3],
    ambient: i64,
    diffuse: i64,
    flags: u32,
    mirror: bool,
    tex: Option<&'t Texture<'t>>,
}

/// The object-to-view transform: `view = (a * pos) * scale + o`.
struct Xf {
    a: [[i64; 3]; 3],
    o: [i64; 3],
    scale: i64,
}

fn mat_mul(p: &[[i64; 3]; 3], q: &[[i64; 3]; 3]) -> [[i64; 3]; 3] {
    let mut m = [[0i64; 3]; 3];
    for (r, row) in m.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = (p[r][0] * q[0][c] + p[r][1] * q[1][c] + p[r][2] * q[2][c]) >> 16;
        }
    }
    m
}

fn mat_vec(m: &[[i64; 3]; 3], v: [i64; 3]) -> [i64; 3] {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

/// The rotation about X, then Y, then Z, 16.16.
fn rotation(rot: Vec3) -> [[i64; 3]; 3] {
    let (sx, cx) = (sin(rot.x) as i64, cos(rot.x) as i64);
    let (sy, cy) = (sin(rot.y) as i64, cos(rot.y) as i64);
    let (sz, cz) = (sin(rot.z) as i64, cos(rot.z) as i64);
    let one = ONE as i64;
    let rx = [[one, 0, 0], [0, cx, -sx], [0, sx, cx]];
    let ry = [[cy, 0, sy], [0, one, 0], [-sy, 0, cy]];
    let rz = [[cz, -sz, 0], [sz, cz, 0], [0, 0, one]];
    mat_mul(&rz, &mat_mul(&ry, &rx))
}

fn unit3(v: [i128; 3]) -> [i64; 3] {
    let (x, y, z) = unit(v[0], v[1], v[2]);
    [x as i64, y as i64, z as i64]
}

/// The camera's right, up and forward directions.
fn camera_basis(cam: &Camera) -> [[i64; 3]; 3] {
    let one = ONE as i64;
    let mut f = unit3([
        cam.target.x as i128 - cam.pos.x as i128,
        cam.target.y as i128 - cam.pos.y as i128,
        cam.target.z as i128 - cam.pos.z as i128,
    ]);
    if f == [0; 3] {
        f = [0, 0, -one];
    }
    // right = forward x world up (0, 1, 0)
    let mut r = unit3([-f[2] as i128, 0, f[0] as i128]);
    if r == [0; 3] {
        r = [one, 0, 0];
    }
    // up = right x forward
    let u = unit3([
        (r[1] * f[2] - r[2] * f[1]) as i128,
        (r[2] * f[0] - r[0] * f[2]) as i128,
        (r[0] * f[1] - r[1] * f[0]) as i128,
    ]);
    [r, u, f]
}

/// `ambient + diffuse * max(0, cos)`, 0..=ONE.
fn intensity(ctx: &Ctx, cos: i64) -> i64 {
    (ctx.ambient + ((ctx.diffuse * cos.max(0)) >> 16)).clamp(0, ONE as i64)
}

/// A colour's channels as 8.8, times an intensity.
fn lit(rgb: u32, i: i64) -> [i32; 3] {
    [16, 8, 0].map(|s| ((((rgb >> s) & 0xFF) as i64 * i) >> 8) as i32)
}

fn dot(a: &[i64; 3], b: &[i64; 3]) -> i64 {
    (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) >> 16
}

impl Ctx<'_> {
    /// One vertex to view space (and the screen), lit when `normal` is given.
    fn vertex(&self, xf: &Xf, v: &Vertex, normal: Option<Vec3>) -> Xv {
        let pos = [v.pos.x as i64, v.pos.y as i64, v.pos.z as i64];
        let ap = mat_vec(&xf.a, pos); // 32.32, at most 2^49
        let coord =
            |r: usize| ((((ap[r] as i128 * xf.scale as i128) >> 32) as i64).clamp(-LIMIT, LIMIT) + xf.o[r]).clamp(-LIMIT, LIMIT);
        let c = match normal {
            Some(n) => {
                let nv = mat_vec(&xf.a, [n.x as i64, n.y as i64, n.z as i64]);
                let mut n = unit3(nv.map(|x| x as i128));
                if xf.scale < 0 {
                    n = n.map(|x| -x);
                }
                lit(v.rgb, intensity(self, dot(&n, &self.light)))
            }
            None => lit(v.rgb, ONE as i64),
        };
        let p = Cv {
            x: coord(0),
            y: coord(1),
            d: coord(2),
            c,
            u: v.u.clamp(-UV_MAX, UV_MAX),
            v: v.v.clamp(-UV_MAX, UV_MAX),
            edge: true,
        };
        let oc = self.proj.outcode(&p);
        let r = if oc == 0 { self.proj.project(&p) } else { Rv::default() };
        Xv { p, oc, r }
    }

    /// Draws one transformed triangle; true unless it was culled, clipped away or degenerate.
    fn triangle(&self, canvas: &mut Canvas, depth: Option<&mut [i32]>, t: [&Xv; 3]) -> bool {
        let height = canvas.height();
        match self.setup(t) {
            Some(poly) => {
                self.raster(canvas, depth, &poly, 0, height);
                true
            }
            None => false,
        }
    }

    /// The screen polygon of a transformed triangle (lit, clipped, facing checked), or `None` if
    /// it was culled, clipped away or degenerate.
    fn setup(&self, t: [&Xv; 3]) -> Option<ScreenPoly> {
        if t[0].oc & t[1].oc & t[2].oc != 0 {
            return None;
        }
        let mut cv = [t[0].p, t[1].p, t[2].p];
        // Flat: one colour for the face, from its normal (front and back: back faces drawn with
        // NO_CULL are lit as seen from behind).
        let mut back_c = None;
        if self.flags & SMOOTH == 0 {
            let e1 = [0, 1, 2].map(|k| cv[1].coord(k) as i128 - cv[0].coord(k) as i128);
            let e2 = [0, 1, 2].map(|k| cv[2].coord(k) as i128 - cv[0].coord(k) as i128);
            // view space (x, y, d) is left-handed, so the outward normal is -(e1 x e2)
            let mut n = unit3([
                e1[2] * e2[1] - e1[1] * e2[2],
                e1[0] * e2[2] - e1[2] * e2[0],
                e1[1] * e2[0] - e1[0] * e2[1],
            ]);
            if self.mirror {
                n = n.map(|x| -x);
            }
            let cos = dot(&n, &self.light);
            let base = [0, 1, 2].map(|k| (cv[0].c[k] as i64 + cv[1].c[k] as i64 + cv[2].c[k] as i64) / 3);
            let shade = |i: i64| base.map(|b| ((b * i) >> 16) as i32);
            let front = shade(intensity(self, cos));
            back_c = Some(shade(intensity(self, -cos)));
            for p in &mut cv {
                p.c = front;
            }
        }
        let mut rv = [Rv::default(); clip::MAX_POLY];
        let mut edges = [true; clip::MAX_POLY];
        let n;
        if t[0].oc | t[1].oc | t[2].oc == 0 {
            for k in 0..3 {
                rv[k] = t[k].r;
                rv[k].c = cv[k].c;
            }
            n = 3;
        } else {
            let mut poly = Poly::new(cv[0], cv[1], cv[2]);
            self.proj.clip(&mut poly, t[0].oc | t[1].oc | t[2].oc);
            if poly.n < 3 {
                return None;
            }
            for k in 0..poly.n {
                rv[k] = self.proj.project(&poly.v[k]);
                edges[k] = poly.v[k].edge;
            }
            n = poly.n;
        }
        // Facing from the polygon's signed area (negative = counter-clockwise on the screen, y down).
        let mut area = 0i64;
        for k in 0..n {
            let (a, b) = (&rv[k], &rv[(k + 1) % n]);
            area += a.x as i64 * b.y as i64 - b.x as i64 * a.y as i64;
        }
        if area == 0 {
            return None;
        }
        let front = (area < 0) != self.mirror;
        if !front {
            if self.flags & NO_CULL == 0 {
                return None;
            }
            if let Some(c) = back_c {
                for p in &mut rv[..n] {
                    p.c = c;
                }
            }
        }
        Some(ScreenPoly { rv, edges, n })
    }

    /// Draws a screen polygon on a canvas that holds the rows from `top` on of a picture
    /// `height` rows high (all of it, or a band).
    fn raster(&self, canvas: &mut Canvas, mut depth: Option<&mut [i32]>, poly: &ScreenPoly, top: i64, height: usize) {
        let (rv, n) = (&poly.rv, poly.n);
        if self.flags & WIREFRAME != 0 {
            for k in 0..n {
                if poly.edges[k] {
                    raster::line(canvas, depth.as_deref_mut(), &rv[k], &rv[(k + 1) % n], top, height);
                }
            }
        } else {
            for k in 1..n - 1 {
                raster::fill(canvas, depth.as_deref_mut(), &[rv[0], rv[k], rv[k + 1]], self.tex, top);
            }
        }
    }
}

/// A triangle on the screen after clipping: a convex polygon of `n` corners; `edges` says which
/// sides are the triangle's own (drawn in wireframe) rather than made by clipping.
struct ScreenPoly {
    rv: [Rv; clip::MAX_POLY],
    edges: [bool; clip::MAX_POLY],
    n: usize,
}

/// The pixel rows a polygon (or triangle) with these screen corners can touch: lines and fills
/// together, a little more than either (28.4 sub-pixels; clamped as the rasterisers clamp).
fn rows_of(rv: &[Rv]) -> (i64, i64) {
    let y = |r: &Rv| r.y.clamp(-raster::COORD_MAX, raster::COORD_MAX) as i64;
    let lo = rv.iter().map(y).min().unwrap_or(0);
    let hi = rv.iter().map(y).max().unwrap_or(0);
    (lo.div_euclid(16) - 1, hi.div_euclid(16) + 1)
}

impl Cv {
    fn coord(&self, k: usize) -> i64 {
        match k {
            0 => self.x,
            1 => self.y,
            _ => self.d,
        }
    }
}

/// Grows `v` to `n` entries (contents unspecified), fallibly.
fn grow<T: Copy + Default>(v: &mut Vec<T>, n: usize) -> Result<(), Error> {
    if v.len() < n {
        v.try_reserve_exact(n - v.len()).map_err(|_| Error::NoMemory)?;
        v.resize(n, T::default());
    }
    Ok(())
}

/// Sets each vertex's `normal` to the average of the unit normals of the faces around it (zero
/// for unused vertices). Indices as in [`Mesh`]; out-of-range ones are skipped.
pub fn compute_normals(vertices: &mut [Vertex], indices: Option<&[u32]>) {
    for v in vertices.iter_mut() {
        v.normal = Vec3::ZERO;
    }
    let count = indices.map_or(vertices.len(), |i| i.len()) / 3;
    for t in 0..count {
        let idx = [0, 1, 2].map(|k| indices.map_or(3 * t + k, |i| i[3 * t + k] as usize));
        if idx.iter().any(|&i| i >= vertices.len()) {
            continue;
        }
        let p = idx.map(|i| vertices[i].pos);
        let e1 = [p[1].x as i128 - p[0].x as i128, p[1].y as i128 - p[0].y as i128, p[1].z as i128 - p[0].z as i128];
        let e2 = [p[2].x as i128 - p[0].x as i128, p[2].y as i128 - p[0].y as i128, p[2].z as i128 - p[0].z as i128];
        let (x, y, z) = unit(
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        );
        for i in idx {
            let n = &mut vertices[i].normal;
            *n = Vec3::new(n.x.saturating_add(x), n.y.saturating_add(y), n.z.saturating_add(z));
        }
    }
}

/// The renderer: camera, light, depth buffer and scratch memory. Creating one allocates nothing.
#[derive(Debug, Default)]
pub struct Renderer {
    camera: Camera,
    light: Light,
    depth: Vec<i32>,
    depth_w: usize,
    depth_h: usize,
    cache: Vec<Xv>,
    normals: Vec<Vertex>,
}

impl Renderer {
    pub const fn new() -> Renderer {
        Renderer {
            camera: Camera::DEFAULT,
            light: Light::DEFAULT,
            depth: Vec::new(),
            depth_w: 0,
            depth_h: 0,
            cache: Vec::new(),
            normals: Vec::new(),
        }
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn set_camera(&mut self, camera: Camera) {
        self.camera = camera;
    }

    pub fn light(&self) -> Light {
        self.light
    }

    pub fn set_light(&mut self, light: Light) {
        self.light = light;
    }

    /// Clears the depth buffer (call once per frame, with the canvas cleared).
    pub fn clear_depth(&mut self) {
        self.depth.fill(i32::MAX);
    }

    /// The depth buffer: `width * height` values, row by row, for the last canvas size drawn to
    /// (`i32::MAX` = nothing drawn).
    pub fn depth(&self) -> &[i32] {
        &self.depth[..(self.depth_w * self.depth_h).min(self.depth.len())]
    }

    /// Frees the depth buffer and the scratch memory.
    pub fn free(&mut self) {
        *self = Renderer { camera: self.camera, light: self.light, ..Renderer::new() };
    }

    /// Makes the depth buffer fit the canvas; a new size starts cleared.
    fn fit_depth(&mut self, w: usize, h: usize) -> Result<(), Error> {
        if w > MAX_TARGET || h > MAX_TARGET {
            return Err(Error::TargetTooBig);
        }
        if (w, h) != (self.depth_w, self.depth_h) || self.depth.len() != w * h {
            self.depth = Vec::new();
            self.depth_w = 0;
            self.depth_h = 0;
            grow(&mut self.depth, w * h)?;
            self.depth.fill(i32::MAX);
            self.depth_w = w;
            self.depth_h = h;
        }
        Ok(())
    }

    fn ctx<'t>(&self, w: usize, h: usize, flags: u32, mirror: bool, tex: Option<&'t Texture<'t>>) -> Ctx<'t> {
        let basis = camera_basis(&self.camera);
        let l = self.light.dir;
        let light = unit3(mat_vec(&basis, [l.x as i64, l.y as i64, l.z as i64]).map(|x| x as i128));
        Ctx {
            proj: Proj::new(w, h, &self.camera),
            basis,
            light,
            ambient: self.light.ambient.clamp(0, ONE) as i64,
            diffuse: self.light.diffuse.clamp(0, ONE) as i64,
            flags,
            mirror,
            tex,
        }
    }

    fn xf(&self, ctx: &Ctx, t: &Transform) -> Xf {
        let a = mat_mul(&ctx.basis, &rotation(t.rot));
        let rel = [
            t.pos.x as i64 - self.camera.pos.x as i64,
            t.pos.y as i64 - self.camera.pos.y as i64,
            t.pos.z as i64 - self.camera.pos.z as i64,
        ];
        let o = mat_vec(&ctx.basis, rel).map(|x| x >> 16);
        Xf { a, o, scale: t.scale as i64 }
    }

    /// Draws a mesh with the model transform `xf` and the flags ([`SMOOTH`], [`WIREFRAME`],
    /// [`NO_CULL`], [`NORMALS`]); `tex` maps a texture with the vertices' `u`, `v`. Returns the
    /// triangles drawn (not culled, clipped away or degenerate).
    ///
    /// Scratch memory: 88 bytes per vertex (the size of the transformed vertex; plus 36 per vertex
    /// for smooth shading without [`NORMALS`]), kept for the next call; [`Renderer::free`] gives
    /// it back.
    pub fn draw_mesh(
        &mut self,
        canvas: &mut Canvas,
        mesh: &Mesh,
        xf: &Transform,
        flags: u32,
        tex: Option<&Texture>,
    ) -> Result<u32, Error> {
        let verts = mesh.vertices;
        if verts.len() > MAX_VERTICES {
            return Err(Error::TooManyVertices);
        }
        if let Some(ind) = mesh.indices {
            if ind.len() > MAX_INDICES {
                return Err(Error::TooManyIndices);
            }
            if ind.iter().any(|&i| i as usize >= verts.len()) {
                return Err(Error::BadIndex);
            }
        }
        let (w, h) = (canvas.width(), canvas.height());
        self.fit_depth(w, h)?;
        if w == 0 || h == 0 || verts.is_empty() {
            return Ok(0);
        }
        grow(&mut self.cache, verts.len())?;
        let smooth = flags & SMOOTH != 0;
        let computed = smooth && flags & NORMALS == 0;
        if computed {
            grow(&mut self.normals, verts.len())?;
            let tmp = &mut self.normals[..verts.len()];
            tmp.copy_from_slice(verts);
            compute_normals(tmp, mesh.indices);
        }
        let ctx = self.ctx(w, h, flags, xf.scale < 0, tex);
        let x = self.xf(&ctx, xf);
        let normals = &self.normals[..];
        let transform = |first: usize, out: &mut [Xv]| {
            for (k, slot) in out.iter_mut().enumerate() {
                let (i, v) = (first + k, &verts[first + k]);
                let normal = if computed {
                    Some(normals[i].normal)
                } else if smooth {
                    Some(v.normal)
                } else {
                    None
                };
                *slot = ctx.vertex(&x, v, normal);
            }
        };
        match parallel().filter(|_| verts.len() >= MIN_PARALLEL_VERTICES) {
            Some((cpus, run)) => {
                // In parts of the cache, one per CPU and a few more.
                let parts = (cpus * 2).min(MAX_BANDS);
                let per = verts.len().div_ceil(parts);
                let cache = Shared(self.cache.as_mut_ptr());
                let part = |p: usize| {
                    let first = (p * per).min(verts.len());
                    let n = per.min(verts.len() - first);
                    // Each part writes only its own entries.
                    transform(first, unsafe { core::slice::from_raw_parts_mut(cache.get().add(first), n) });
                };
                run(parts, &part);
            }
            None => transform(0, &mut self.cache[..verts.len()]),
        }
        let count = mesh.indices.map_or(verts.len(), |i| i.len()) / 3;
        if let Some((cpus, run)) = parallel() {
            let bands = (cpus * 2).min(MAX_BANDS).min(h / MIN_BAND_ROWS);
            if bands > 1 && count >= MIN_PARALLEL_TRIANGLES {
                return Ok(self.draw_bands(canvas, mesh, &ctx, count, bands, run));
            }
        }
        let depth = &mut self.depth[..w * h];
        let mut drawn = 0;
        for t in 0..count {
            let idx = [0, 1, 2].map(|k| mesh.indices.map_or(3 * t + k, |i| i[3 * t + k] as usize));
            let tri = idx.map(|i| &self.cache[i]);
            if ctx.triangle(canvas, Some(&mut *depth), tri) {
                drawn += 1;
            }
        }
        Ok(drawn)
    }

    /// `draw_mesh`'s triangles, the transformed vertices in `cache`, drawn by several CPUs at
    /// once: the picture is cut into `bands` bands of rows, and each band draws every triangle
    /// that reaches into it, into its own rows only. Each pixel sees the same triangles in the
    /// same order as when drawn by one CPU, so the picture is exactly the same.
    fn draw_bands(&mut self, canvas: &mut Canvas, mesh: &Mesh, ctx: &Ctx, count: usize, bands: usize, run: ParallelFor) -> u32 {
        let (w, h, pitch) = (canvas.width(), canvas.height(), canvas.pitch());
        let pixels = Shared(canvas.pixels_mut().as_mut_ptr());
        let depth = Shared(self.depth.as_mut_ptr());
        let cache = &self.cache[..];
        let band_top = |b: usize| b * h / bands;
        let drawn = AtomicU32::new(0);
        let band = |b: usize| {
            let (top, end) = (band_top(b), band_top(b + 1));
            let rows = end - top;
            // This band's rows of the canvas and of the depth buffer: no other band touches them.
            let (px, dp) = unsafe {
                (
                    core::slice::from_raw_parts_mut(pixels.get().add(top * pitch), (rows - 1) * pitch + w),
                    core::slice::from_raw_parts_mut(depth.get().add(top * w), rows * w),
                )
            };
            let Some(mut c) = Canvas::new(px, w, rows, pitch) else { return };
            let mut d = Some(dp);
            let (top_i, end_i) = (top as i64, end as i64);
            let mut mine = 0;
            for t in 0..count {
                let idx = [0, 1, 2].map(|k| mesh.indices.map_or(3 * t + k, |i| i[3 * t + k] as usize));
                let tri = idx.map(|i| &cache[i]);
                // A triangle is counted by the band holding its top row (the first or the last
                // band when that is off the picture).
                let counts = |(lo, _): (i64, i64)| (top..end).contains(&(lo.clamp(0, h as i64 - 1) as usize));
                if tri.iter().all(|v| v.oc == 0) {
                    let r = rows_of(&[tri[0].r, tri[1].r, tri[2].r]);
                    if (r.1 < top_i || r.0 >= end_i) && !counts(r) {
                        continue;
                    }
                }
                let Some(poly) = ctx.setup(tri) else { continue };
                let r = rows_of(&poly.rv[..poly.n]);
                if counts(r) {
                    mine += 1;
                }
                if r.1 >= top_i && r.0 < end_i {
                    ctx.raster(&mut c, d.as_deref_mut(), &poly, top_i, h);
                }
            }
            drawn.fetch_add(mine, Ordering::Relaxed);
        };
        run(bands, &band);
        drawn.load(Ordering::Relaxed)
    }

    /// Draws one triangle given in world space (`.vex` `g3d_triangle`). The flags as for
    /// [`Renderer::draw_mesh`]; smooth shading needs [`NORMALS`] here, otherwise it is flat.
    /// Returns 1, or 0 if it was culled, clipped away or degenerate.
    pub fn draw_triangle(
        &mut self,
        canvas: &mut Canvas,
        tri: &[Vertex; 3],
        flags: u32,
        tex: Option<&Texture>,
    ) -> Result<u32, Error> {
        let (w, h) = (canvas.width(), canvas.height());
        self.fit_depth(w, h)?;
        if w == 0 || h == 0 {
            return Ok(0);
        }
        let flags = if flags & NORMALS == 0 { flags & !SMOOTH } else { flags };
        let ctx = self.ctx(w, h, flags, false, tex);
        let x = self.xf(&ctx, &Transform::IDENTITY);
        let normal = |v: &Vertex| (flags & SMOOTH != 0).then_some(v.normal);
        let xv = [0, 1, 2].map(|k| ctx.vertex(&x, &tri[k], normal(&tri[k])));
        let depth = &mut self.depth[..w * h];
        Ok(ctx.triangle(canvas, Some(depth), [&xv[0], &xv[1], &xv[2]]) as u32)
    }

    /// Fills a triangle given in screen coordinates (either winding, no culling, lighting or
    /// clipping beyond the canvas), with the depth test if `depth_test`. For 2D effects and exact
    /// tests. Returns whether any pixel centre was inside it.
    pub fn draw_screen_triangle(
        &mut self,
        canvas: &mut Canvas,
        tri: &[ScreenVertex; 3],
        tex: Option<&Texture>,
        depth_test: bool,
    ) -> Result<bool, Error> {
        let (w, h) = (canvas.width(), canvas.height());
        if w > MAX_TARGET || h > MAX_TARGET {
            return Err(Error::TargetTooBig);
        }
        let rv = tri.map(|s| Rv {
            x: s.x,
            y: s.y,
            z: s.z,
            q: s.q,
            c: [16, 8, 0].map(|k| (((s.rgb >> k) & 0xFF) << 8) as i32),
            u: s.u,
            v: s.v,
        });
        let depth = if depth_test {
            self.fit_depth(w, h)?;
            Some(&mut self.depth[..w * h])
        } else {
            None
        };
        Ok(raster::fill(canvas, depth, &rv, tex, 0))
    }
}

