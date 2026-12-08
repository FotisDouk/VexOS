//! OBJ: the `.obj` model parser for the model viewer. It turns the text of a Wavefront `.obj` file
//! into meshes [`crate::g3d::Renderer`] draws as they are.
//!
//! * **What is read:** `v x y z` (an optional 4th number, the weight, is ignored; `r g b` after
//!   it, 0 to 1, give vertex colours, used if every vertex has them), `vn x y z`, and `f` with
//!   corners `v`, `v/vt`, `v//vn` or `v/vt/vn`. Indices are 1-based, or negative to count back
//!   from the last one defined (`-1` is the latest); positive ones may point forward. Polygons of
//!   3 or more corners become a fan of triangles. Numbers are decimals with an optional sign,
//!   point and exponent (`-1.5`, `.5`, `2.`, `1e-3`), parsed to 32.32 fixed point.
//! * **Ignored without an error:** blank lines, `#` comments (also after a statement), `o`, `g`,
//!   `s`, `vt` (counted, so `v/vt` indices are checked), `mtllib`, `usemtl`, `l`, `p`. A UTF-8 byte
//!   order mark, CRLF or lone CR line ends, tabs, and a missing last newline are fine.
//! * **Refused** with an [`Error`] that names the line: any other statement (`not a valid .obj
//!   line`), a malformed or out-of-range number, a `v` with other than 3, 4, 6 or 7 numbers, a `vn`
//!   with other than 3, a face with fewer than 3 corners or a bad corner, and an index that points
//!   at nothing. Also no faces, and the limits: [`MAX_TRIANGLES`] triangles, [`MAX_POINTS`]
//!   vertices and normals.
//! * **The result**, a [`Model`]: positions centred on the bounding box of the vertices the faces
//!   use and scaled so its longest side is 1.0 (16.16 coordinates from -0.5 to 0.5), a unit normal
//!   on every vertex (the file's, or the average of the faces around it), a colour (the file's, or
//!   one [`Model::set_color`] sets), and triangles split into parts of at most
//!   [`PART_VERTICES`] vertices, so any model within the limits is drawable by `draw_mesh`.
//! * **Memory:** [`scan`] counts the file without allocating; [`Info::memory`] is then an upper
//!   bound on everything [`parse`] allocates plus the renderer's scratch for drawing the model, so
//!   a caller can refuse a model before loading it. [`parse`] checks it against a budget, and every
//!   allocation is fallible besides.
//!
//! Like the rest of the crate: integer only, never panics on any input.

use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use crate::canvas::Canvas;
use crate::fixed::{unit, Vec3, ONE};
use crate::g3d::{self, Mesh, Renderer, Transform, Vertex, NORMALS};

/// The most triangles in a model (`g3d`'s per-draw limit).
pub const MAX_TRIANGLES: usize = g3d::MAX_INDICES / 3;
/// The most `v` lines, and the most `vn` lines, in a file.
pub const MAX_POINTS: usize = 4_000_000;
/// The most vertices in one part of a model (at most `g3d`'s per-draw limit; smaller parts keep
/// the renderer's scratch memory small, and a part is one draw call).
pub const PART_VERTICES: usize = 65_535;
const _: () = assert!(PART_VERTICES <= g3d::MAX_VERTICES);
/// The colour of a model without vertex colours, until [`Model::set_color`].
pub const DEFAULT_RGB: u32 = 0xC0C0C0;

/// No normal (in a vertex key).
const NONE: u32 = u32::MAX;
/// Marks the first index of each polygon's first triangle while building (cleared before the
/// model is returned).
const FAN_START: u32 = 1 << 31;

/// What an index or a count is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// `v`
    Vertex,
    /// `vn`
    Normal,
    /// `vt`
    TexCoord,
}

impl What {
    fn name(self) -> &'static str {
        match self {
            What::Vertex => "vertex",
            What::Normal => "normal",
            What::TexCoord => "texture coordinate",
        }
    }

    fn plural(self) -> &'static str {
        match self {
            What::Vertex => "vertices",
            What::Normal => "normals",
            What::TexCoord => "texture coordinates",
        }
    }
}

/// Why a file was refused. `Display` gives the message after `model: NAME: ` (the spec's
/// wording); line numbers count from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A number or an index that is malformed, or a coordinate of 2^31 or more.
    BadNumber { line: usize },
    /// An unknown statement, a wrong count of numbers or corners, or a corner like `1/2/3/4`.
    BadLine { line: usize },
    /// A face corner pointing at nothing: index 0, past the end, or counting back too far.
    /// `count` is how many there are (for a negative index: defined before that line).
    BadIndex { line: usize, what: What, index: i64, count: usize },
    /// More than [`MAX_TRIANGLES`].
    TooManyTriangles { count: usize },
    /// More than [`MAX_POINTS`] `v` or `vn` lines.
    TooMany { what: What, count: usize },
    /// The file has no `f` lines.
    NoFaces,
    /// The model needs `needed` bytes ([`Info::memory`]) and the budget or the heap is smaller.
    NoMemory { needed: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match *self {
            Error::BadNumber { line } => write!(f, "line {line}: bad number"),
            Error::BadLine { line } => write!(f, "line {line}: not a valid .obj line"),
            Error::BadIndex { line, what, index, count } => {
                write!(f, "face on line {line} uses {} {index} but there ", what.name())?;
                match count {
                    0 => write!(f, "are none"),
                    1 => write!(f, "is only 1"),
                    n => write!(f, "are only {n}"),
                }
            }
            Error::TooManyTriangles { count } => {
                write!(f, "{count} triangles is too many (at most {MAX_TRIANGLES})")
            }
            Error::TooMany { what, count } => {
                write!(f, "{count} {} is too many (at most {MAX_POINTS})", what.plural())
            }
            Error::NoFaces => write!(f, "no faces found"),
            Error::NoMemory { .. } => write!(f, "not enough memory"),
        }
    }
}

/// What [`scan`] counted in a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// Lines in the file.
    pub lines: usize,
    /// `v` lines.
    pub vertices: usize,
    /// `vn` lines.
    pub normals: usize,
    /// `vt` lines.
    pub tex_coords: usize,
    /// `f` lines.
    pub faces: usize,
    /// Face corners, all faces together.
    pub corners: usize,
    /// Triangles after splitting the polygons (a face of `k` corners gives `k - 2`).
    pub triangles: usize,
    /// Every vertex has a colour.
    pub colors: bool,
    /// Some face corner has a normal (`v//vn` or `v/vt/vn`): the viewer starts smooth-shaded.
    pub has_normals: bool,
    /// Every face corner has a normal (no normals need computing).
    pub all_normals: bool,
}

impl Info {
    /// The most mesh vertices [`parse`] can make (one per distinct vertex and normal pair, per
    /// part).
    pub fn mesh_vertices_bound(&self) -> usize {
        let distinct = self.corners.min(self.vertices.saturating_mul(self.normals.saturating_add(1)));
        // A part is closed when it may not have room for three more vertices; below that there is
        // only one part, so no vertex is repeated.
        if distinct <= PART_VERTICES - 3 {
            distinct
        } else {
            self.triangles.saturating_mul(3)
        }
    }

    /// An upper bound, in bytes, on the memory [`parse`] allocates at its peak, plus what the
    /// renderer keeps for drawing the model ([`Renderer::draw_mesh`]'s scratch for the largest
    /// part). Not counted: the file's own bytes and the depth buffer (4 bytes per pixel of the
    /// canvas). Exact for the vertex arrays when the file has no `vn`, otherwise up to about 6
    /// times too high for them.
    pub fn memory(&self) -> usize {
        let ub = self.mesh_vertices_bound();
        let terms = [
            self.vertices.saturating_mul(size_of::<[i64; 3]>()),
            if self.colors { self.vertices.saturating_mul(size_of::<u32>()) } else { 0 },
            if self.all_normals { 0 } else { self.vertices.saturating_mul(size_of::<Vec3>()) },
            self.normals.saturating_mul(size_of::<Vec3>()),
            self.triangles.saturating_mul(3 * size_of::<u32>()),
            ub.saturating_mul(size_of::<[u32; 2]>()),
            table_cap(ub).saturating_mul(size_of::<[u32; 3]>()),
            parts_bound(ub).saturating_mul(size_of::<Part>()),
            ub.saturating_mul(size_of::<Vertex>()),
            ub.min(PART_VERTICES).saturating_mul(g3d::SCRATCH_PER_VERTEX),
        ];
        terms.iter().fold(0usize, |a, &t| a.saturating_add(t))
    }
}

/// The hash table's size for `ub` mesh vertices: at most half full.
fn table_cap(ub: usize) -> usize {
    (2 * ub.min(PART_VERTICES)).next_power_of_two().max(16)
}

/// The most parts `ub` mesh vertices can need (every part but the last holds more than
/// `PART_VERTICES - 3`).
fn parts_bound(ub: usize) -> usize {
    ub / (PART_VERTICES - 2) + 1
}

/// A range of [`Model`]'s vertices and indices that is drawn as one mesh; its indices count from
/// its first vertex.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Part {
    first_vertex: usize,
    vertices: usize,
    first_index: usize,
    indices: usize,
}

/// A loaded model, ready to draw.
#[derive(Debug)]
pub struct Model {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    parts: Vec<Part>,
    info: Info,
    min: [i64; 3],
    max: [i64; 3],
}

impl Model {
    /// The file's counts (the info overlay's vertices and triangles are `info().vertices` and
    /// `info().triangles`).
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// The bounding box of the vertices the faces use, in the file's units as 32.32 fixed point
    /// (see [`Decimal`]): `(min, max)`.
    pub fn bounds(&self) -> ([i64; 3], [i64; 3]) {
        (self.min, self.max)
    }

    /// Whether the file gave normals (start smooth-shaded) or not (start flat).
    pub fn has_normals(&self) -> bool {
        self.info.has_normals
    }

    /// Whether the vertices carry the file's colours.
    pub fn has_colors(&self) -> bool {
        self.info.colors
    }

    /// Colours the model `rgb`, unless it has its own vertex colours.
    pub fn set_color(&mut self, rgb: u32) {
        if !self.info.colors {
            for v in self.vertices.iter_mut() {
                v.rgb = rgb & 0xFF_FFFF;
            }
        }
    }

    /// All mesh vertices, every part's one after another.
    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices
    }

    /// The number of parts (meshes): 1 unless the model needs more than [`PART_VERTICES`]
    /// vertices.
    pub fn parts(&self) -> usize {
        self.parts.len()
    }

    /// Part `i` as a mesh for [`Renderer::draw_mesh`] (draw it with [`NORMALS`]: every vertex has
    /// a unit normal).
    pub fn mesh(&self, i: usize) -> Option<Mesh<'_>> {
        let p = self.parts.get(i)?;
        Some(Mesh {
            vertices: self.vertices.get(p.first_vertex..p.first_vertex + p.vertices)?,
            indices: Some(self.indices.get(p.first_index..p.first_index + p.indices)?),
        })
    }

    /// Draws every part with `flags` (plus [`NORMALS`]); returns the triangles drawn.
    pub fn draw(&self, r: &mut Renderer, canvas: &mut Canvas, xf: &Transform, flags: u32) -> Result<u32, g3d::Error> {
        let mut drawn = 0u32;
        for i in 0..self.parts.len() {
            if let Some(mesh) = self.mesh(i) {
                drawn = drawn.saturating_add(r.draw_mesh(canvas, &mesh, xf, flags | NORMALS, None)?);
            }
        }
        Ok(drawn)
    }

    /// The bytes the model holds.
    pub fn memory(&self) -> usize {
        self.vertices.capacity() * size_of::<Vertex>()
            + self.indices.capacity() * size_of::<u32>()
            + self.parts.capacity() * size_of::<Part>()
    }
}

/// A 32.32 number shown as a decimal with at most 3 places (`-1.25`, `0.333`, `12`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decimal(pub i64);

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // thousandths, rounded half away from zero
        let a = self.0.unsigned_abs() as u128;
        let k = (a * 1000 + (1 << 31)) >> 32;
        let (int, mut frac) = (k / 1000, k % 1000);
        if self.0 < 0 && k != 0 {
            write!(f, "-")?;
        }
        write!(f, "{int}")?;
        if frac != 0 {
            let mut places = 3;
            while frac % 10 == 0 {
                frac /= 10;
                places -= 1;
            }
            write!(f, ".{frac:0places$}")?;
        }
        Ok(())
    }
}

/// Counts a file and checks everything but the indices' ranges (which [`parse`] checks), without
/// allocating.
pub fn scan(src: &[u8]) -> Result<Info, Error> {
    let mut info = Info { all_normals: true, ..Info::default() };
    let mut colored = 0usize;
    for (line, text) in lines(src) {
        info.lines = line;
        match statement(text).map_err(|b| b.at(line))? {
            Stmt::V(_, rgb) => {
                info.vertices += 1;
                colored += rgb.is_some() as usize;
            }
            Stmt::Vn(_) => info.normals += 1,
            Stmt::Vt => info.tex_coords += 1,
            Stmt::F(rest) => {
                let mut k = 0usize;
                for tok in tokens(rest) {
                    let c = corner(tok).map_err(|b| b.at(line))?;
                    if c.vn.is_some() {
                        info.has_normals = true;
                    } else {
                        info.all_normals = false;
                    }
                    k += 1;
                }
                if k < 3 {
                    return Err(Error::BadLine { line });
                }
                info.faces += 1;
                info.corners += k;
                info.triangles += k - 2;
            }
            Stmt::Skip => {}
        }
    }
    info.colors = info.vertices > 0 && colored == info.vertices;
    if info.triangles > MAX_TRIANGLES {
        return Err(Error::TooManyTriangles { count: info.triangles });
    }
    if info.vertices > MAX_POINTS {
        return Err(Error::TooMany { what: What::Vertex, count: info.vertices });
    }
    if info.normals > MAX_POINTS {
        return Err(Error::TooMany { what: What::Normal, count: info.normals });
    }
    if info.faces == 0 {
        return Err(Error::NoFaces);
    }
    Ok(info)
}

/// Reads a model. Refuses it with [`Error::NoMemory`] before allocating anything if
/// [`Info::memory`] is over `budget` (pass `usize::MAX` for no limit), or later if an allocation
/// fails.
pub fn parse(src: &[u8], budget: usize) -> Result<Model, Error> {
    let info = scan(src)?;
    let needed = info.memory();
    if needed > budget {
        return Err(Error::NoMemory { needed });
    }
    Builder::new(info).map_err(|_| Error::NoMemory { needed })?.run(src, needed)
}

// ---- lines, statements, numbers ----

/// The lines of a file: `(number, text)`, without the line end (`\n`, `\r\n` or `\r`).
struct Lines<'a> {
    src: &'a [u8],
    pos: usize,
    number: usize,
}

fn lines(src: &[u8]) -> Lines<'_> {
    let pos = if src.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
    Lines { src, pos, number: 0 }
}

impl<'a> Iterator for Lines<'a> {
    type Item = (usize, &'a [u8]);

    fn next(&mut self) -> Option<(usize, &'a [u8])> {
        let rest = self.src.get(self.pos..).filter(|r| !r.is_empty())?;
        let end = rest.iter().position(|&b| b == b'\n' || b == b'\r').unwrap_or(rest.len());
        let crlf = rest.get(end) == Some(&b'\r') && rest.get(end + 1) == Some(&b'\n');
        self.pos += end + if crlf { 2 } else { 1 };
        self.number += 1;
        Some((self.number, &rest[..end]))
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | 0x0B | 0x0C)
}

fn tokens(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| is_space(b)).filter(|t| !t.is_empty())
}

/// What is wrong with a line, before the line number is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bad {
    Number,
    Line,
}

impl Bad {
    fn at(self, line: usize) -> Error {
        match self {
            Bad::Number => Error::BadNumber { line },
            Bad::Line => Error::BadLine { line },
        }
    }
}

/// One line, read.
enum Stmt<'a> {
    /// Position and colour (32.32).
    V([i64; 3], Option<[i64; 3]>),
    Vn([i64; 3]),
    Vt,
    /// A face: the text after `f`.
    F(&'a [u8]),
    Skip,
}

fn statement(text: &[u8]) -> Result<Stmt<'_>, Bad> {
    let text = match text.iter().position(|&b| b == b'#') {
        Some(i) => &text[..i],
        None => text,
    };
    let start = text.iter().position(|&b| !is_space(b)).unwrap_or(text.len());
    let text = &text[start..];
    let key_len = text.iter().position(|&b| is_space(b)).unwrap_or(text.len());
    let (key, rest) = text.split_at(key_len);
    match key {
        b"" | b"o" | b"g" | b"s" | b"mtllib" | b"usemtl" | b"l" | b"p" => Ok(Stmt::Skip),
        b"vt" => Ok(Stmt::Vt),
        b"f" => Ok(Stmt::F(rest)),
        b"v" | b"vn" => {
            let mut n = [0i64; 7];
            let mut k = 0;
            for tok in tokens(rest) {
                let slot = n.get_mut(k).ok_or(Bad::Line)?;
                *slot = number(tok).ok_or(Bad::Number)?;
                k += 1;
            }
            match (key, k) {
                (b"vn", 3) => Ok(Stmt::Vn([n[0], n[1], n[2]])),
                (b"v", 3 | 4) => Ok(Stmt::V([n[0], n[1], n[2]], None)),
                (b"v", 6) => Ok(Stmt::V([n[0], n[1], n[2]], Some([n[3], n[4], n[5]]))),
                (b"v", 7) => Ok(Stmt::V([n[0], n[1], n[2]], Some([n[4], n[5], n[6]]))),
                _ => Err(Bad::Line),
            }
        }
        _ => Err(Bad::Line),
    }
}

/// A face corner's indices as written.
struct Corner {
    v: i64,
    vt: Option<i64>,
    vn: Option<i64>,
}

/// `v`, `v/vt`, `v//vn` or `v/vt/vn` (an empty `vt` or `vn` counts as absent).
fn corner(tok: &[u8]) -> Result<Corner, Bad> {
    let mut parts = tok.split(|&b| b == b'/');
    let v = parts.next().unwrap_or(b"");
    let vt = parts.next().filter(|p| !p.is_empty());
    let vn = parts.next().filter(|p| !p.is_empty());
    if parts.next().is_some() || v.is_empty() {
        return Err(Bad::Line);
    }
    let idx = |p: Option<&[u8]>| match p {
        None => Ok(None),
        Some(p) => index(p).map(Some).ok_or(Bad::Number),
    };
    Ok(Corner { v: index(v).ok_or(Bad::Number)?, vt: idx(vt)?, vn: idx(vn)? })
}

/// An integer with an optional sign; `None` when it is not digits or does not fit an `i64`.
fn index(t: &[u8]) -> Option<i64> {
    let (neg, digits) = match t.split_first() {
        Some((b'-', d)) => (true, d),
        Some((b'+', d)) => (false, d),
        _ => (false, t),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut n = 0i64;
    for &d in digits {
        n = n.checked_mul(10)?.checked_add((d - b'0') as i64)?;
    }
    Some(if neg { -n } else { n })
}

/// Significant digits kept (more are dropped; 10^19 < 2^64).
const DIGITS: u32 = 19;

/// A decimal number as 32.32 fixed point, rounded to nearest. `None` if malformed or if its size
/// is 2^31 or more. Tiny values become 0.
pub(crate) fn number(t: &[u8]) -> Option<i64> {
    let (neg, t) = match t.split_first() {
        Some((b'-', r)) => (true, r),
        Some((b'+', r)) => (false, r),
        _ => (false, t),
    };
    let mut mant = 0u64;
    let mut kept = 0u32;
    let mut exp = 0i64;
    let mut any = false;
    let mut i = 0;
    // the integer part
    while let Some(&d) = t.get(i).filter(|d| d.is_ascii_digit()) {
        any = true;
        if mant != 0 || d != b'0' {
            if kept < DIGITS {
                mant = mant * 10 + (d - b'0') as u64;
                kept += 1;
            } else {
                exp += 1;
            }
        }
        i += 1;
    }
    // the fraction
    if t.get(i) == Some(&b'.') {
        i += 1;
        while let Some(&d) = t.get(i).filter(|d| d.is_ascii_digit()) {
            any = true;
            if kept < DIGITS {
                if mant != 0 || d != b'0' {
                    mant = mant * 10 + (d - b'0') as u64;
                    kept += 1;
                }
                exp -= 1;
            }
            i += 1;
        }
    }
    if !any {
        return None;
    }
    // the exponent
    if matches!(t.get(i), Some(b'e' | b'E')) {
        i += 1;
        let eneg = match t.get(i) {
            Some(b'-') => {
                i += 1;
                true
            }
            Some(b'+') => {
                i += 1;
                false
            }
            _ => false,
        };
        let mut e = 0i64;
        let mut digits = false;
        while let Some(&d) = t.get(i).filter(|d| d.is_ascii_digit()) {
            e = (e * 10 + (d - b'0') as i64).min(1_000_000);
            digits = true;
            i += 1;
        }
        if !digits {
            return None;
        }
        exp += if eneg { -e } else { e };
    }
    if i != t.len() {
        return None;
    }
    if mant == 0 {
        return Some(0);
    }
    let v: u128 = if exp >= 0 {
        // at least 10^exp, so 2^31 or more from exp = 10 on
        if exp > 9 {
            return None;
        }
        (mant as u128 * 10u128.pow(exp as u32)) << 32
    } else {
        let d = -exp;
        // mant << 32 is below 10^29: past that the value rounds to 0
        if d > 30 {
            return Some(0);
        }
        let p = 10u128.pow(d as u32);
        ((mant as u128) << 32).saturating_add(p / 2) / p
    };
    if v > i64::MAX as u128 {
        return None;
    }
    Some(if neg { -(v as i64) } else { v as i64 })
}

/// A reference's 0-based index: `i` is 1-based, or negative to count back from `so_far` (defined
/// before this line); `total` is the count in the whole file.
fn resolve(i: i64, so_far: usize, total: usize) -> Option<usize> {
    if i > 0 {
        let k = (i - 1) as u64;
        (k < total as u64).then_some(k as usize)
    } else if i < 0 {
        let k = so_far as i64 + i;
        (k >= 0).then_some(k as usize)
    } else {
        None
    }
}

/// A unit normal (16.16) from 32.32 numbers.
fn unit_normal(n: [i64; 3]) -> Vec3 {
    let (x, y, z) = unit(n[0] as i128, n[1] as i128, n[2] as i128);
    Vec3::new(x, y, z)
}

/// `0x00RRGGBB` from three 32.32 channels, 0 to 1 (clamped).
fn color(c: [i64; 3]) -> u32 {
    let ch = |v: i64| ((v.clamp(0, 1 << 32) * 255 + (1 << 31)) >> 32) as u32;
    ch(c[0]) << 16 | ch(c[1]) << 8 | ch(c[2])
}

/// `a / b` rounded to nearest (half away from zero), for `b > 0`.
fn div_round(a: i128, b: i128) -> i128 {
    if a >= 0 {
        (a + b / 2) / b
    } else {
        -((-a + b / 2) / b)
    }
}

// ---- building ----

/// An empty vector with room for exactly `n`, or `Err` if that can't be allocated.
fn try_vec<T>(n: usize) -> Result<Vec<T>, ()> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| ())?;
    Ok(v)
}

/// Pushes without ever reallocating past what was counted (an `Err` if it would).
fn push<T>(v: &mut Vec<T>, x: T) -> Result<(), ()> {
    if v.len() == v.capacity() {
        v.try_reserve(1).map_err(|_| ())?;
    }
    v.push(x);
    Ok(())
}

/// Open addressing from `(position, normal)` to the part's vertex number.
struct Table {
    /// `[position + 1, normal, vertex]`; position 0 = empty.
    slots: Vec<[u32; 3]>,
}

impl Table {
    fn new(cap: usize) -> Result<Table, ()> {
        let mut slots = try_vec(cap)?;
        slots.resize(cap, [0; 3]);
        Ok(Table { slots })
    }

    fn clear(&mut self) {
        self.slots.fill([0; 3]);
    }

    /// The slot holding `key`, or the empty slot where it goes (`None` if the table is full).
    fn find(&self, key: [u32; 2]) -> Option<usize> {
        let mask = self.slots.len().wrapping_sub(1);
        let h = (key[0] as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (key[1] as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        let mut i = (h ^ (h >> 29)) as usize & mask;
        for _ in 0..self.slots.len() {
            let s = self.slots.get(i).copied().unwrap_or([0; 3]);
            if s[0] == 0 || (s[0] == key[0] + 1 && s[1] == key[1]) {
                return Some(i);
            }
            i = (i + 1) & mask;
        }
        None
    }
}

/// The second pass: everything [`scan`] counted, allocated exactly.
struct Builder {
    info: Info,
    /// 32.32 from the file, then 16.16 once normalised.
    pos: Vec<[i64; 3]>,
    rgb: Vec<u32>,
    normals: Vec<Vec3>,
    /// `(position, normal or NONE)` of each mesh vertex.
    keys: Vec<[u32; 2]>,
    indices: Vec<u32>,
    parts: Vec<Part>,
    table: Table,
}

impl Builder {
    fn new(info: Info) -> Result<Builder, ()> {
        let ub = info.mesh_vertices_bound();
        let mut parts = try_vec(parts_bound(ub))?;
        push(&mut parts, Part::default())?;
        Ok(Builder {
            info,
            pos: try_vec(info.vertices)?,
            rgb: if info.colors { try_vec(info.vertices)? } else { Vec::new() },
            normals: try_vec(info.normals)?,
            keys: try_vec(ub)?,
            indices: try_vec(info.triangles.saturating_mul(3))?,
            parts,
            table: Table::new(table_cap(ub))?,
        })
    }

    fn run(mut self, src: &[u8], needed: usize) -> Result<Model, Error> {
        let oom = Error::NoMemory { needed };
        let mut tex = 0usize;
        for (line, text) in lines(src) {
            match statement(text).map_err(|b| b.at(line))? {
                Stmt::V(p, c) => {
                    push(&mut self.pos, p).map_err(|_| oom)?;
                    if self.info.colors {
                        push(&mut self.rgb, c.map_or(DEFAULT_RGB, color)).map_err(|_| oom)?;
                    }
                }
                Stmt::Vn(n) => push(&mut self.normals, unit_normal(n)).map_err(|_| oom)?,
                Stmt::Vt => tex += 1,
                Stmt::F(rest) => self.face(rest, line, tex, oom)?,
                Stmt::Skip => {}
            }
        }
        if self.keys.is_empty() {
            return Err(Error::NoFaces);
        }
        self.table = Table { slots: Vec::new() };
        let (min, max) = self.normalise();
        let acc = face_normals(&self.info, &self.parts, &mut self.indices, &self.keys, &self.pos).map_err(|_| oom)?;
        let mut vertices: Vec<Vertex> = try_vec(self.keys.len()).map_err(|_| oom)?;
        for &[p, n] in &self.keys {
            let q = self.pos.get(p as usize).copied().unwrap_or([0; 3]);
            let normal = if n != NONE {
                self.normals.get(n as usize).copied().unwrap_or(Vec3::ZERO)
            } else {
                acc.get(p as usize).copied().unwrap_or(Vec3::ZERO)
            };
            let rgb = self.rgb.get(p as usize).copied().unwrap_or(DEFAULT_RGB);
            let pos = Vec3::new(q[0] as i32, q[1] as i32, q[2] as i32);
            push(&mut vertices, Vertex { pos, rgb, normal, u: 0, v: 0 }).map_err(|_| oom)?;
        }
        Ok(Model { vertices, indices: self.indices, parts: self.parts, info: self.info, min, max })
    }

    /// Reads one face's corners and adds its fan of triangles.
    fn face(&mut self, rest: &[u8], line: usize, tex: usize, oom: Error) -> Result<(), Error> {
        let mut first = None;
        let mut prev = None;
        let mut prev_first = true;
        for tok in tokens(rest) {
            let c = corner(tok).map_err(|b| b.at(line))?;
            let reference = |i: i64, so_far: usize, total: usize, what: What| {
                resolve(i, so_far, total).ok_or(Error::BadIndex {
                    line,
                    what,
                    index: i,
                    count: if i < 0 { so_far } else { total },
                })
            };
            let p = reference(c.v, self.pos.len(), self.info.vertices, What::Vertex)?;
            if let Some(t) = c.vt {
                reference(t, tex, self.info.tex_coords, What::TexCoord)?;
            }
            let n = match c.vn {
                Some(n) => reference(n, self.normals.len(), self.info.normals, What::Normal)? as u32,
                None => NONE,
            };
            let key = [p as u32, n];
            match (first, prev) {
                (None, _) => first = Some(key),
                (Some(_), None) => prev = Some(key),
                (Some(f), Some(b)) => {
                    let start = prev_first;
                    self.triangle([f, b, key], start).map_err(|_| oom)?;
                    prev_first = false;
                    prev = Some(key);
                }
            }
        }
        Ok(())
    }

    /// Adds a triangle to the current part, starting a new part when it may not fit. `start`: the
    /// first triangle of its polygon.
    fn triangle(&mut self, corners: [[u32; 2]; 3], start: bool) -> Result<(), ()> {
        let mut part = *self.parts.last().ok_or(())?;
        if part.vertices + 3 > PART_VERTICES {
            part = Part { first_vertex: self.keys.len(), vertices: 0, first_index: self.indices.len(), indices: 0 };
            push(&mut self.parts, part)?;
            self.table.clear();
        }
        for (k, key) in corners.into_iter().enumerate() {
            let slot = self.table.find(key).ok_or(())?;
            let s = self.table.slots.get(slot).copied().ok_or(())?;
            let local = if s[0] == 0 {
                let local = part.vertices as u32;
                push(&mut self.keys, key)?;
                if let Some(s) = self.table.slots.get_mut(slot) {
                    *s = [key[0] + 1, key[1], local];
                }
                part.vertices += 1;
                local
            } else {
                s[2]
            };
            push(&mut self.indices, if start && k == 0 { local | FAN_START } else { local })?;
        }
        part.indices += 3;
        if let Some(last) = self.parts.last_mut() {
            *last = part;
        }
        Ok(())
    }

    /// Centres the positions on the box of the used ones and scales its longest side to 1.0, in
    /// place (to 16.16). Returns the box in the file's 32.32.
    fn normalise(&mut self) -> ([i64; 3], [i64; 3]) {
        let mut min = [i64::MAX; 3];
        let mut max = [i64::MIN; 3];
        for &[p, _] in &self.keys {
            let q = self.pos.get(p as usize).copied().unwrap_or([0; 3]);
            for k in 0..3 {
                min[k] = min[k].min(q[k]);
                max[k] = max[k].max(q[k]);
            }
        }
        let extent = (0..3).map(|k| max[k] as i128 - min[k] as i128).max().unwrap_or(0);
        for q in self.pos.iter_mut() {
            for k in 0..3 {
                q[k] = if extent == 0 {
                    0
                } else {
                    let twice = 2 * q[k] as i128 - (min[k] as i128 + max[k] as i128);
                    div_round(twice * ONE as i128, 2 * extent).clamp(i32::MIN as i128, i32::MAX as i128) as i64
                };
            }
        }
        (min, max)
    }
}

/// Clears the [`FAN_START`] marks and returns, for each position, the average unit normal of the
/// polygons around it (only if some corner has no normal of its own; else empty). Each polygon
/// counts once per corner whatever its number of triangles: a fan's first triangle adds to all
/// three of its corners, the others only to their last one.
fn face_normals(info: &Info, parts: &[Part], indices: &mut [u32], keys: &[[u32; 2]], pos: &[[i64; 3]]) -> Result<Vec<Vec3>, ()> {
    let mut acc: Vec<Vec3> = Vec::new();
    if !info.all_normals {
        acc = try_vec(pos.len())?;
        acc.resize(pos.len(), Vec3::ZERO);
    }
    for part in parts {
        let ind = indices.get_mut(part.first_index..part.first_index + part.indices).unwrap_or(&mut []);
        for tri in ind.chunks_exact_mut(3) {
            let start = tri[0] & FAN_START != 0;
            tri[0] &= !FAN_START;
            if acc.is_empty() {
                continue;
            }
            let p = [0, 1, 2].map(|k| keys.get(part.first_vertex + tri[k] as usize).map_or(0, |key| key[0] as usize));
            let q = p.map(|i| pos.get(i).copied().unwrap_or([0; 3]).map(|c| c as i128));
            let e1 = [q[1][0] - q[0][0], q[1][1] - q[0][1], q[1][2] - q[0][2]];
            let e2 = [q[2][0] - q[0][0], q[2][1] - q[0][1], q[2][2] - q[0][2]];
            let (x, y, z) = unit(
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            );
            for (k, i) in p.into_iter().enumerate() {
                if let (true, Some(n)) = (start || k == 2, acc.get_mut(i)) {
                    *n = Vec3::new(n.x.saturating_add(x), n.y.saturating_add(y), n.z.saturating_add(z));
                }
            }
        }
    }
    for n in acc.iter_mut() {
        *n = n.normalize();
    }
    Ok(acc)
}
