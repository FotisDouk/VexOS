//! The eye: an animated wallpaper made of text characters (`theme wallpaper eye`).
//!
//! An alien eye as coloured ASCII art. The picture is first worked out as light, then turned
//! into characters the way an ASCII artist works: each text cell is looked at in eight places
//! (two across, four down), and the character whose real shape in the 8x16 font best matches
//! that pattern is picked. So an edge comes out as `/`, `\`, `_`, `(` or `"` where it runs, and a
//! tone as the density of the characters. A cell keeps its character while that is still nearly
//! the best one, so strokes do not flicker as the picture moves.
//!
//! The eye: a long, slanted opening whose lids curve in to needle points at both corners, between
//! dark lids with glowing lines along them. Round it, the same pointed outline again and again in
//! thin glowing lines, and a crown of crystal thorns, longest out of the points, all fading into
//! the dark and lit by the eye's own glow, which breathes. The iris is a burst of sharp rays round
//! a zigzag ring, with pulses of light running outward. The pupil is a V (VexOS's letter) with a
//! white-hot edge. The eyeball is shaded as a sphere lit from the upper left (deep shadow,
//! violet, lavender, white), with a sharp glint on it; the upper lid shades it.
//!
//! Everything moves smoothly: the gaze, the lids, the pupil and the glow are springs. The eye
//! follows a point (the mouse) slowly, blinks slowly and falls asleep when left alone. A click
//! on the V turns it into a glowing heart for a few seconds, a click on the iris is a poke, and a
//! double-click sends a pulse it answers as if talking (see [`Eye::click`]).
//!
//! The skin is worked out once for a size and colours; each picture only works out the cells
//! between the lids' folds, and the overlays. Only integers are used and nothing panics.

use crate::fixed;
use alloc::vec::Vec;

/// The colours of the eye as `0x00RRGGBB`; the theme's `eye.sclera`, `eye.vein`, `eye.iris`,
/// `eye.ring` and `eye.pupil`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EyeColors {
    /// The brightest light: the glints, the white-hot rim of the pupil.
    pub sclera: u32,
    /// The glow: the hot middle of the iris, the eye's light on the skin, embers and waves.
    pub vein: u32,
    /// The iris.
    pub iris: u32,
    /// The outer iris, the lids and the scales.
    pub ring: u32,
    /// The V in the iris.
    pub pupil: u32,
}

/// One text cell: the character, its colour, and the glow behind it (0: the desktop's black).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cell {
    pub ch: u8,
    pub fg: u32,
    pub bg: u32,
}

/// Milliseconds between two pictures (60 a second).
pub const FRAME_MS: u64 = 16;
/// The iris's flames move out one step this often (between steps only what moved is drawn).
const FLOW_MS: i64 = 120;
/// Left alone this long (no pointer movement, no click) it falls asleep.
pub const SLEEP_AFTER_MS: u64 = 60_000;
/// How many ways a click can go (see [`Eye::click`]).
pub const CLICK_KINDS: u32 = 3;
/// Two presses this close in time (and place) are a double-click, as on the desktop.
pub const DOUBLE_MS: u64 = 400;

/// Lengths: a text cell is 2 x 4 samples (each 4x4 pixels of the 8x16 font) and a sample is
/// `U` long, so a cell is 128 wide and 256 tall.
const U: i64 = 64;
const CELL_W: i64 = 2 * U;
const CELL_H: i64 = 4 * U;

/// The characters the picture is drawn with, and how much of each part of the character is ink
/// in the 8x16 font: two columns of 4x4 pixels by four rows (top left, top right, and down), in
/// sixteenths. Measured on the VGA BIOS's font; other 8x16 fonts are close enough. No letters:
/// they read as text.
const GLYPHS: [(u8, [u8; 8]); 26] = [
    (b'.', [0, 0, 0, 0, 2, 2, 0, 0]),
    (b':', [0, 0, 2, 2, 2, 2, 0, 0]),
    (b'-', [0, 0, 4, 3, 0, 0, 0, 0]),
    (b'=', [0, 0, 3, 3, 3, 3, 0, 0]),
    (b'+', [0, 0, 5, 5, 2, 2, 0, 0]),
    (b'*', [0, 0, 8, 8, 4, 4, 0, 0]),
    (b'o', [0, 0, 7, 6, 9, 8, 0, 0]),
    (b'#', [2, 2, 10, 9, 10, 9, 0, 0]),
    (b'@', [3, 2, 10, 10, 11, 7, 0, 0]),
    (b'`', [5, 1, 0, 0, 0, 0, 0, 0]),
    (b'\'', [6, 0, 2, 0, 0, 0, 0, 0]),
    (b',', [0, 0, 0, 0, 3, 3, 2, 0]),
    (b'_', [0, 0, 0, 0, 0, 0, 4, 4]),
    (b';', [0, 0, 2, 2, 4, 2, 0, 0]),
    (b'~', [6, 4, 0, 0, 0, 0, 0, 0]),
    (b'^', [7, 5, 0, 0, 0, 0, 0, 0]),
    (b'"', [6, 6, 1, 1, 0, 0, 0, 0]),
    (b'/', [0, 0, 1, 6, 7, 0, 0, 0]),
    (b'\\', [1, 0, 10, 1, 1, 8, 0, 0]),
    (b'|', [2, 2, 3, 3, 4, 4, 0, 0]),
    (b'<', [0, 2, 5, 3, 3, 5, 0, 0]),
    (b'>', [2, 0, 3, 5, 5, 3, 0, 0]),
    (b'(', [1, 3, 8, 0, 5, 3, 0, 0]),
    (b')', [3, 1, 0, 8, 3, 5, 0, 0]),
    (b'[', [4, 2, 8, 0, 8, 2, 0, 0]),
    (b']', [2, 4, 0, 8, 2, 8, 0, 0]),
];

/// The first `RAMP` of `GLYPHS`, lightest to densest: an even tone is one of these.
const RAMP: usize = 9;
/// How much ink the densest characters have in each part: full light asks for this much.
const ENVELOPE: [i64; 8] = [5, 5, 11, 11, 11, 11, 3, 3];
/// Tones that differ less than this within a cell are an even tone; more is an edge or a line.
const EDGE: i64 = 230;
/// The characters' light is a little stronger than the picture's, as ink covers half a cell.
const GAIN: i64 = 1350;
/// The glow behind the characters, in thousandths of the light round them.
const GLOW: i64 = 330;

/// The slant of the eye: its outer corner (on the right) is higher, by this many thousandths.
const SLANT: i64 = 120;
/// The outlines round the eye, in thousandths of the one through the lids' folds (see
/// `Eye::shape_e`): thin glowing lines, the near ones brightest.
const OUTLINES: [i64; 5] = [1080, 1240, 1450, 1720, 2060];
/// How hollow the outlines' sides are, in thousandths (0: straight, a diamond).
const HOLLOW: i64 = 450;
/// The thorns: this many round the eye, growing out of this outline.
const THORNS: i64 = 18;
const THORN_BASE: i64 = 1240;
/// The eyeball is a ball `Geo::rb` across, turned to look: at most this far left or right and
/// up or down, in 8192ths of a turn (about 48 and 25 degrees).
const YAW_MAX: i64 = 1100;
const PITCH_MAX: i64 = 560;
/// The iris is a cap on the ball, this wide: the sine and cosine of its edge's angle from its
/// middle (41 degrees).
const IRIS_SIN: i64 = 656;
const IRIS_COS: i64 = 755;
/// The outlines fade from `FADE` and are gone at `END`.
const FADE: i64 = 1500;
const END: i64 = 2500;
/// Half a line's thickness.
const LINE: i64 = U * 55 / 100;
/// The light, from the upper left (x right, y down, thousandths).
const LIGHT: (i64, i64) = (-530, -850);

const MAX_PARTICLES: usize = 56;
const MAX_RIPPLES: usize = 6;

const BLINK_CLOSE_MS: i64 = 260;
const BLINK_HOLD_MS: i64 = 70;
const BLINK_OPEN_MS: i64 = 470;
const BLINK_TOTAL_MS: u64 = (BLINK_CLOSE_MS + BLINK_HOLD_MS + BLINK_OPEN_MS) as u64 + 20;
/// How long a poke's lid movements take.
const POKE_MS: u64 = 70 + 520 + 1100 + 20;

// --- numbers ---

fn isqrt(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    fixed::isqrt(n as u64) as i64
}

fn hash(a: u32, b: u32, c: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA6B) ^ c.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// 3t^2 - 2t^3 on 0..1000.
fn smooth(t: i64) -> i64 {
    let t = t.clamp(0, 1000);
    t * t * (3000 - 2 * t) / 1_000_000
}

/// A triangle wave: 0 to 1000 and back over `period`.
fn tri(t: i64, period: i64) -> i64 {
    let m = t.rem_euclid(period.max(1)) * 2000 / period.max(1);
    if m > 1000 {
        2000 - m
    } else {
        m
    }
}

/// Smooth noise 0..1000 along `x` (thousandths of a step) that repeats every `wrap` steps.
fn vnoise(seed: u32, x: i64, wrap: i64) -> i64 {
    let w = wrap.max(1);
    let i = x.div_euclid(1000);
    let a = (hash(seed, i.rem_euclid(w) as u32, 1) % 1000) as i64;
    let b = (hash(seed, (i + 1).rem_euclid(w) as u32, 1) % 1000) as i64;
    a + (b - a) * smooth(x.rem_euclid(1000)) / 1000
}

/// `a` to `b`, `k` thousandths of the way.
pub fn mix(a: u32, b: u32, k: i64) -> u32 {
    let k = k.clamp(0, 1000) as u32;
    let ch = |s: u32| ((((a >> s) & 0xFF) * (1000 - k) + ((b >> s) & 0xFF) * k) / 1000) << s;
    ch(16) | ch(8) | ch(0)
}

/// `c` at `k` thousandths of its brightness.
fn scale(c: u32, k: i64) -> u32 {
    mix(0, c, k)
}

/// `a` and `b` together (light adds up), each channel at most 255.
pub fn add(a: u32, b: u32) -> u32 {
    let ch = |s: u32| (((a >> s) & 0xFF) + ((b >> s) & 0xFF)).min(255) << s;
    ch(16) | ch(8) | ch(0)
}

fn brightest(c: u32) -> i64 {
    ((c >> 16) & 0xFF).max((c >> 8) & 0xFF).max(c & 0xFF) as i64
}

/// Sine and cosine of `a` 1024ths of a turn, in thousandths.
fn sin1k(a: i64) -> i64 {
    fixed::sin((a.rem_euclid(1024) * 64) as i32) as i64 * 1000 / 65536
}

fn cos1k(a: i64) -> i64 {
    sin1k(a + 256)
}

/// Sine and cosine of `a` 8192ths of a turn, in thousandths.
fn sin8k(a: i64) -> i64 {
    fixed::sin((a.rem_euclid(8192) * 8) as i32) as i64 * 1000 / 65536
}

fn cos8k(a: i64) -> i64 {
    sin8k(a + 2048)
}

/// Sine of `a` thousandths of a radian, in thousandths (scattering sparks).
fn sin_milli(a: i64) -> i64 {
    sin1k(a * 1024 / 6283)
}

fn cos_milli(a: i64) -> i64 {
    cos1k(a * 1024 / 6283)
}

/// The angle of (`x`, `y`) in 1024ths of a turn, 0 along +x and growing towards +y.
fn atan2(atan: &[u8; 257], y: i64, x: i64) -> i64 {
    let (ax, ay) = (x.abs(), y.abs());
    if ax == 0 && ay == 0 {
        return 0;
    }
    let (lo, hi) = if ax >= ay { (ay, ax) } else { (ax, ay) };
    let mut a = atan[((lo * 256) / hi).clamp(0, 256) as usize] as i64;
    if ay > ax {
        a = 256 - a;
    }
    if x < 0 {
        a = 512 - a;
    }
    if y < 0 {
        a = 1024 - a;
    }
    a & 1023
}

/// A heart at (`x`, `y`) thousandths of the iris from its middle: how far outside it (less than
/// 0 inside). Two round lobes on top and a point below.
fn heart(x: i64, y: i64) -> i64 {
    let x = x.abs();
    let lobe = isqrt((x - 250) * (x - 250) + (y + 200) * (y + 200)) - 290;
    // the point: the lobes' outer sides down to (0, 640)
    let side = (x * 840 + (y - 640) * 540) / 999;
    lobe.min(side.max(-200 - y))
}

/// A value that eases to a target like a damped spring: smooth, with no jumps in speed.
/// `x` and `v` are what the rest sees; the state itself is kept a thousand times finer, so a
/// slow approach does not stall.
#[derive(Clone, Copy, Default)]
struct Spring {
    x: i64,
    v: i64,
    xf: i64,
    vf: i64,
}

impl Spring {
    fn at(x: i64) -> Spring {
        Spring { x, v: 0, xf: x * 1000, vf: 0 }
    }

    /// Moves `dt` ms towards `target`; `omega` is the stiffness (per second), `zeta` the damping
    /// in thousandths (1000: no overshoot, less: it overshoots and settles).
    fn step(&mut self, target: i64, omega: i64, zeta: i64, dt: i64) {
        let mut left = dt;
        while left > 0 {
            let h = left.min(8);
            left -= h;
            let acc = omega * omega * (target * 1000 - self.xf) - 2 * zeta * omega * self.vf / 1000;
            self.vf += acc * h / 1000;
            self.xf += self.vf * h / 1000;
        }
        self.x = self.xf / 1000;
        self.v = self.vf / 1000;
    }
}

#[derive(Clone, Copy, Default)]
struct Particle {
    alive: bool,
    /// Position in square units (a cell is 1000 wide and 2000 tall), speed in units a second.
    x: i64,
    y: i64,
    vx: i64,
    vy: i64,
    born: u64,
    life: u64,
    /// 0 ember, 1 spark, 2 purple spark.
    kind: u8,
}

#[derive(Clone, Copy, Default)]
struct Ripple {
    alive: bool,
    x: i64,
    y: i64,
    born: u64,
    /// Units a second.
    speed: i64,
    life: u64,
}

/// Where the eye is on the grid (in `U`s), fixed for a size.
#[derive(Clone, Copy, Default)]
struct Geo {
    cx: i64,
    cy: i64,
    /// Half the opening's width.
    a: i64,
    /// The upper lid's line above the middle, the lower one's below it.
    bu: i64,
    bl: i64,
    /// The lids, between the rim and the fold.
    pu: i64,
    pl: i64,
    /// The ball's radius.
    rb: i64,
    /// The outlines' height above and below the middle (see `Eye::shape_e`).
    sk_up: i64,
    sk_dn: i64,
    /// The cells that can change with the lids and the iris.
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
}

/// One column of samples: where it is, and where the lids are in it.
#[derive(Clone, Copy, Default)]
struct Column {
    /// x from the middle of the eye.
    ex: i32,
    /// Added to `y - cy` for the eye's slanted y.
    shear: i32,
    /// The lids' lines wide open, and where they meet when shut.
    top: i32,
    bottom: i32,
    meet: i32,
    /// The plates' heights here (0 past the corners).
    pu: i32,
    pl: i32,
}

/// The colours, worked out from [`EyeColors`].
#[derive(Clone, Copy)]
struct Pal {
    c: EyeColors,
    white: u32,
    hot: u32,
    skin_dark: u32,
    skin_lit: u32,
    lid_dark: u32,
    rim: u32,
    /// The eyeball from its darkest (0) to its brightest (63): deep shadow, violet, lavender,
    /// white, so it reads as a lit sphere.
    ball: [u32; 64],
    /// The heart the V turns into: light purple at the top, red at the point.
    heart_top: u32,
    heart_low: u32,
    /// The iris from the middle (0) to its edge (63) at full light.
    iris: [u32; 64],
}

/// What one picture needs, worked out from the state.
struct Frame {
    t: i64,
    /// How far open the upper and the lower lid are, 0 to 1000.
    up: i64,
    dn: i64,
    /// The ball's middle (from the eye's middle), and how it is turned: the sines and cosines
    /// of its turn left or right (yaw) and up or down (pitch), in thousandths.
    bx: i64,
    by: i64,
    syaw: i64,
    cyaw: i64,
    spit: i64,
    cpit: i64,
    /// For the sqrt table: (rb^2 - r^2) * inv_rb2 >> 32 is its index.
    inv_rb2: i64,
    /// The V, in thousandths of the iris: the top ends at (+-vw, vt), the point at (0, va),
    /// arms vth thick at most; vlen2 is an arm's length squared.
    vw: i64,
    vt: i64,
    va: i64,
    vth: i64,
    vlen2: i64,
    flare: i64,
    /// The light the eye throws on the skin, 0 to 1000.
    glow: i64,
    /// The V's purple glow after a click on it, and how far it has turned into a heart, 0 to
    /// 1000.
    spark: i64,
    heart: i64,
}

#[derive(Clone)]
pub struct Eye {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    next: Vec<Cell>,
    /// The picture before the overlays: the skin, worked out once for the size and colours, and
    /// the cells between the folds as last worked out.
    work: Vec<Cell>,
    /// Each cell's light (the mean of its samples), for the glow.
    light: Vec<u32>,
    /// What the cells between the folds were last worked out for (lids, glow, flare), and the
    /// cells the iris reached.
    last_key: [i64; 4],
    last_iris: [i64; 10],
    last_live: (usize, usize, usize, usize),
    /// Whether the last picture worked out the ball again.
    ball_drawn: bool,
    /// How close each cell is to the eye's light (0 to 255; 0 between the lids).
    near: Vec<u8>,
    /// The character each cell got last (an index in `GLYPHS` plus one, 0 blank).
    pick: Vec<u8>,
    /// Whether a cell can change with the lids and the iris.
    dynamic: Vec<bool>,
    columns: Vec<Column>,
    /// The iris's pattern: 256 angles by 64 radii, and the flames that run through it, 256 by 32.
    iris_tex: Vec<u8>,
    flow_tex: Vec<u8>,
    /// `sqrt(i / 2048) * 1000` for `i` in `0..=4096`.
    roots: Vec<u16>,
    geo: Geo,
    pal: Option<Pal>,
    atan: [u8; 257],
    tone: [u16; 256],
    gaze_x: Spring,
    gaze_y: Spring,
    lid: Spring,
    pupil: Spring,
    squint: Spring,
    /// 0 to 1000 and falling: what the last click set.
    flinch: i64,
    dilate: i64,
    /// The V's purple glow, the squint after a poke, and how long the V stays a heart (1000 at
    /// a click on it, falling).
    spark: i64,
    wince: i64,
    fond: i64,
    /// How far the V has turned into a heart, eased.
    heart: Spring,
    /// When a poke began (`u64::MAX`: none), and how open its lids were then, so a new one goes
    /// on from there instead of starting over.
    poke_at: u64,
    poke_k0: i64,
    /// The last press, for double-clicks.
    last_down: (u64, i64, i64),
    /// When a double-click's pulse reaches the iris (`u64::MAX`: none), and the answer: its
    /// seed and the last syllable seen.
    talk_at: u64,
    talk_seed: u32,
    talk_seen: i64,
    /// While `now` is before this, the gaze is snapping to a clicked point.
    snap_until: u64,
    snap_to: (i64, i64),
    particles: [Particle; MAX_PARTICLES],
    ripples: [Ripple; MAX_RIPPLES],
    seed: u32,
    last_click: u32,
    last_ms: u64,
    /// When the blink in progress began, or `u64::MAX`.
    blink_from: u64,
    blinks_left: u8,
    next_blink: u64,
    next_ember: u64,
    sacc_at: u64,
    sacc: (i64, i64),
    awake_at: u64,
    /// 0 awake to 1000 fast asleep.
    sleep: i64,
}

impl Eye {
    pub fn new(seed: u32) -> Eye {
        let mut atan = [0u8; 257];
        // atan(i / 256) in 1024ths of a turn, rounded, from the sine table: the first angle
        // whose tangent half a step on is past i / 256
        let mut a = 0i64;
        for (i, slot) in atan.iter_mut().enumerate() {
            while a < 128 {
                let half = ((2 * a + 1) * 32) as i32;
                if fixed::sin(half) as i64 * 256 >= i as i64 * fixed::cos(half) as i64 {
                    break;
                }
                a += 1;
            }
            *slot = a as u8;
        }
        let mut tone = [0u16; 256];
        for (l, t) in tone.iter_mut().enumerate() {
            // black up to a black point, so the dark stays clean; then about x^0.75, so the
            // middle tones get a little more ink than a straight line would give them
            let x = ((l as i64 - 14) * 1000 / (255 - 14)).max(0);
            *t = ((isqrt(x * 1000) + x) / 2).clamp(0, 1000) as u16;
        }
        Eye {
            cols: 0,
            rows: 0,
            cells: Vec::new(),
            next: Vec::new(),
            work: Vec::new(),
            light: Vec::new(),
            last_key: [-1; 4],
            last_iris: [-1; 10],
            last_live: (0, 0, 0, 0),
            ball_drawn: false,
            near: Vec::new(),
            pick: Vec::new(),
            dynamic: Vec::new(),
            columns: Vec::new(),
            iris_tex: Vec::new(),
            flow_tex: Vec::new(),
            roots: Vec::new(),
            geo: Geo::default(),
            pal: None,
            atan,
            tone,
            gaze_x: Spring::default(),
            gaze_y: Spring::default(),
            lid: Spring::at(1000),
            pupil: Spring::at(360),
            squint: Spring::default(),
            flinch: 0,
            dilate: 0,
            spark: 0,
            wince: 0,
            fond: 0,
            heart: Spring::default(),
            poke_at: u64::MAX,
            poke_k0: 1000,
            last_down: (u64::MAX, 0, 0),
            talk_at: u64::MAX,
            talk_seed: 0,
            talk_seen: -1,
            snap_until: 0,
            snap_to: (0, 0),
            particles: [Particle::default(); MAX_PARTICLES],
            ripples: [Ripple::default(); MAX_RIPPLES],
            seed: seed | 1,
            last_click: CLICK_KINDS,
            last_ms: 0,
            blink_from: u64::MAX,
            blinks_left: 0,
            next_blink: 3500,
            next_ember: 600,
            sacc_at: 1200,
            sacc: (0, 0),
            awake_at: 0,
            sleep: 0,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The cell at `col`, `row`.
    pub fn cell(&self, col: usize, row: usize) -> Cell {
        if col >= self.cols || row >= self.rows {
            return Cell::default();
        }
        self.cells.get(row * self.cols + col).copied().unwrap_or_default()
    }

    /// The grid's size in cells; false if the memory is not there (the eye is then empty).
    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        if (cols, rows) == (self.cols, self.rows) {
            return true;
        }
        self.cols = 0;
        self.rows = 0;
        self.pal = None;
        self.cells = Vec::new();
        self.next = Vec::new();
        self.work = Vec::new();
        self.light = Vec::new();
        self.near = Vec::new();
        self.pick = Vec::new();
        self.dynamic = Vec::new();
        self.columns = Vec::new();
        let n = cols.saturating_mul(rows);
        if n == 0 {
            return true;
        }
        if n > 1 << 20 || !self.make_room(n, cols * 2) {
            self.resize(0, 0);
            return false;
        }
        self.cols = cols;
        self.rows = rows;
        self.layout();
        true
    }

    fn make_room(&mut self, n: usize, sample_cols: usize) -> bool {
        let ok = self.cells.try_reserve_exact(n).is_ok()
            && self.next.try_reserve_exact(n).is_ok()
            && self.work.try_reserve_exact(n).is_ok()
            && self.light.try_reserve_exact(n).is_ok()
            && self.near.try_reserve_exact(n).is_ok()
            && self.pick.try_reserve_exact(n).is_ok()
            && self.dynamic.try_reserve_exact(n).is_ok()
            && self.columns.try_reserve_exact(sample_cols).is_ok()
            && (!self.iris_tex.is_empty() || self.iris_tex.try_reserve_exact(256 * 64).is_ok())
            && (!self.flow_tex.is_empty() || self.flow_tex.try_reserve_exact(256 * 32).is_ok())
            && (!self.roots.is_empty() || self.roots.try_reserve_exact(4097).is_ok());
        if !ok {
            return false;
        }
        self.cells.resize(n, Cell::default());
        self.next.resize(n, Cell::default());
        self.work.resize(n, Cell::default());
        self.light.resize(n, 0);
        self.near.resize(n, 0);
        self.pick.resize(n, 0);
        self.dynamic.resize(n, false);
        self.columns.resize(sample_cols, Column::default());
        if self.roots.is_empty() {
            self.roots.extend((0..=4096i64).map(|i| isqrt(i * 1_000_000 / 2048) as u16));
        }
        if self.iris_tex.is_empty() {
            self.iris_tex.resize(256 * 64, 0);
            self.flow_tex.resize(256 * 32, 0);
            self.make_iris();
        }
        true
    }

    /// The iris's pattern, the same for every size: fibres that run out from the pupil and curl
    /// a little, pits, a zigzag ring a third of the way out, furrows near the edge, a dark rim.
    fn make_iris(&mut self) {
        const RAYS: i64 = 30;
        for ai in 0..256i64 {
            // which ray, and where across it (-500 to 500)
            let ray = ai * RAYS * 1000 / 256;
            let j = (ray + 500).div_euclid(1000);
            let across = ray - j * 1000;
            let tip = 560 + (hash(41, j.rem_euclid(RAYS) as u32, 0) % 380) as i64;
            // the zigzag ring: sharp teeth
            let zz = 430 + (tri(ai * 1000, 256 * 1000 / 15) - 500) * 14 / 100;
            for si in 0..64i64 {
                let s = si * 1000 / 63;
                let mut b = 200 + (1000 - s) * 12 / 100;
                // sharp rays from the pupil outward, each narrowing to a point; one face of each
                // brighter than the other, like a crystal's
                if s < tip {
                    let half = 420 * (tip - s) / tip;
                    if across.abs() < half {
                        let edge = smooth((half - across.abs()) * 1000 / 70);
                        let face = if across < 0 { 1000 } else { 620 };
                        b += 520 * face / 1000 * edge / 1000 * (tip - s / 2) / tip;
                    }
                }
                b += (1000 - (s - zz).abs() * 1000 / 34).max(0) * 55 / 100;
                // a thin ring outside, and the dark rim
                b += (1000 - (s - 880).abs() * 1000 / 22).max(0) * 45 / 100;
                if s > 905 {
                    b = b * (1000 - (s - 905) * 1000 / 95 * 85 / 100) / 1000;
                }
                self.iris_tex[(ai * 64 + si) as usize] = (b.clamp(0, 1000) * 255 / 1000) as u8;
            }
            // pulses of light that run outward, uneven round the ring
            let uneven = 500 + vnoise(5, ai * 1000 * 12 / 256, 12) / 2;
            for k in 0..32i64 {
                let pulse = smooth(1000 - (k - 3).abs() * 1000 / 4);
                self.flow_tex[(ai * 32 + k) as usize] = (pulse * uneven / 1000 * 255 / 1000) as u8;
            }
        }
    }

    /// The eye's place and size on the grid, and the columns of samples.
    fn layout(&mut self) {
        let (w, h) = (self.cols as i64 * CELL_W, self.rows as i64 * CELL_H);
        let a = (w * 32 / 100).min(h * 125 / 100).max(U);
        let bu = a * 40 / 100;
        let bl = a * 30 / 100;
        let mut g = Geo {
            cx: w / 2,
            cy: h * 48 / 100,
            a,
            bu,
            bl,
            pu: bu * 30 / 100,
            pl: bl * 28 / 100,
            rb: (a * 47 / 100).max(U / 2),
            sk_up: bu * 130 / 100,
            sk_dn: bl * 128 / 100,
            c0: usize::MAX,
            c1: 0,
            r0: usize::MAX,
            r1: 0,
        };
        for (sx, k) in self.columns.iter_mut().enumerate() {
            let ex = sx as i64 * U + U / 2 - g.cx;
            // the inner corner (left) is nearer the middle than the outer one
            let half = if ex < 0 { a * 90 / 100 } else { a * 110 / 100 };
            let xh = (ex * 1000 / half.max(1)).clamp(-2000, 2000);
            *k = Column { ex: ex as i32, shear: (ex * SLANT / 1000) as i32, ..Column::default() };
            if xh.abs() >= 1000 {
                continue;
            }
            // each lid rises from the corners to its peak (the upper one's nearer the inner
            // corner, the lower one's nearer the outer) along a curve hollow towards the corners,
            // so the lids meet in needle points
            let along = |peak: i64| {
                if xh < peak {
                    (xh + 1000) * 1000 / (peak + 1000)
                } else {
                    (1000 - xh) * 1000 / (1000 - peak)
                }
            };
            let hollow = |t: i64, k: i64| t * (1000 - k) / 1000 + t * isqrt(t * 1000) / 1000 * k / 1000;
            let (tu, tl) = (along(-150), along(120));
            let (fu, fl) = (hollow(tu, 700), hollow(tl, 850));
            k.top = (-bu * fu / 1000) as i32;
            k.bottom = (bl * fl / 1000) as i32;
            k.meet = (bl * fl / 1000 * 28 / 100) as i32;
            k.pu = (g.pu * (tu * 4).min(1000) / 1000) as i32;
            k.pl = (g.pl * (tl * 4).min(1000) / 1000) as i32;
        }
        // the cells that can change: those that reach between the folds
        let cols = self.cols;
        for row in 0..self.rows {
            for col in 0..cols {
                let mut dynamic = false;
                for i in 0..2 {
                    let k = self.columns[col * 2 + i];
                    if k.pu == 0 && k.pl == 0 {
                        continue;
                    }
                    let y0 = row as i64 * CELL_H + U / 2 - g.cy + k.shear as i64;
                    let y1 = y0 + 3 * U;
                    let (lo, hi) = ((k.top - k.pu) as i64 - U, (k.bottom + k.pl) as i64 + U);
                    if y1 >= lo && y0 <= hi {
                        dynamic = true;
                    }
                }
                self.dynamic[row * cols + col] = dynamic;
                if dynamic {
                    g.c0 = g.c0.min(col);
                    g.c1 = g.c1.max(col + 1);
                    g.r0 = g.r0.min(row);
                    g.r1 = g.r1.max(row + 1);
                }
            }
        }
        if g.c0 == usize::MAX {
            (g.c0, g.r0) = (0, 0);
        }
        self.geo = g;
    }

    fn make_pal(&mut self, c: &EyeColors) {
        let white = mix(c.sclera, 0xFFFFFF, 400);
        let hot = mix(c.vein, c.sclera, 450);
        let mid = mix(c.vein, c.iris, 300);
        let iris = core::array::from_fn(|i| {
            let s = i as i64 * 1000 / 63;
            if s < 120 {
                mix(white, hot, s * 1000 / 120)
            } else if s < 330 {
                mix(hot, c.vein, (s - 120) * 1000 / 210)
            } else if s < 600 {
                mix(c.vein, mid, (s - 330) * 1000 / 270)
            } else if s < 820 {
                mix(mid, c.iris, (s - 600) * 1000 / 220)
            } else if s < 920 {
                mix(c.iris, c.ring, (s - 820) * 1000 / 100)
            } else {
                mix(c.ring, scale(c.ring, 300), (s - 920) * 1000 / 80)
            }
        });
        let (deep, shade) = (scale(mix(c.ring, c.pupil, 450), 260), scale(c.ring, 620));
        let (mid, lit) = (mix(c.ring, c.iris, 550), mix(c.iris, c.sclera, 620));
        let ball = core::array::from_fn(|i| {
            let d = i as i64 * 1000 / 63;
            if d < 250 {
                mix(deep, shade, d * 1000 / 250)
            } else if d < 550 {
                mix(shade, mid, (d - 250) * 1000 / 300)
            } else if d < 850 {
                mix(mid, lit, (d - 550) * 1000 / 300)
            } else {
                mix(lit, c.sclera, (d - 850) * 1000 / 150)
            }
        });
        self.pal = Some(Pal {
            c: *c,
            white,
            hot,
            skin_dark: scale(c.ring, 40),
            skin_lit: scale(mix(c.ring, c.iris, 400), 250),
            lid_dark: scale(c.ring, 70),
            rim: mix(c.ring, c.iris, 640),
            ball,
            heart_top: mix(c.iris, 0xFFFFFF, 480),
            heart_low: mix(0xFF2050, c.vein, 150),
            iris,
        });
    }

    fn rand(&mut self) -> u32 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        x
    }

    /// The pointer moved or was clicked: the eye is not left alone.
    pub fn wake(&mut self, now_ms: u64) {
        self.awake_at = now_ms;
    }

    /// Whether it is (nearly) asleep.
    pub fn asleep(&self) -> bool {
        self.sleep > 900
    }

    /// Whether a click's effect is still going on.
    pub fn busy(&self) -> bool {
        self.flinch > 0
            || self.dilate > 0
            || self.spark > 0
            || self.wince > 0
            || self.fond > 0
            || self.heart.x > 0
            || self.poke_at != u64::MAX

            || self.talk_at != u64::MAX
            || self.ripples.iter().any(|r| r.alive)
            || self.particles.iter().any(|p| p.alive && p.kind != 0)
    }

    fn spawn(&mut self, p: Particle) {
        if let Some(slot) = self.particles.iter_mut().find(|s| !s.alive) {
            *slot = p;
        }
    }

    fn ripple(&mut self, now: u64, x: i64, y: i64, speed: i64, life: u64) {
        let slot = self.ripples.iter().position(|r| !r.alive).unwrap_or(0);
        self.ripples[slot] = Ripple { alive: true, x, y, born: now, speed, life };
    }

    /// A length in `U`s as square units (a cell 1000 wide).
    fn square(v: i64) -> i64 {
        v * 1000 / CELL_W
    }

    /// A press at (`x`, `y`) in the grid's square units (`x` = column * 1000, `y` = row * 2000).
    /// What the eye does depends on where: on the V, it turns into a glowing heart (light purple
    /// to red) for a few seconds, with purple sparks; on the iris, it was poked, so the lids shut
    /// tight and open again slowly, squinting; elsewhere, nothing. A double-click anywhere sends
    /// a pulse from the pointer, and when it reaches the iris the eye answers in pulses, as if
    /// it were talking.
    pub fn click(&mut self, now_ms: u64, x: i64, y: i64) {
        let (t, lx, ly) = self.last_down;
        if t != u64::MAX && now_ms.saturating_sub(t) <= DOUBLE_MS && (x - lx).abs() < 4000 && (y - ly).abs() < 6000 {
            self.last_down = (u64::MAX, 0, 0);
            self.react(2, now_ms, x, y);
            return;
        }
        self.last_down = (now_ms, x, y);
        match self.hit(now_ms, x, y) {
            Some(kind) => self.react(kind, now_ms, x, y),
            None => self.wake(now_ms),
        }
    }

    /// What a press at (`x`, `y`) lands on: `Some(0)` the V, `Some(1)` the iris, `None` the rest.
    fn hit(&self, now_ms: u64, x: i64, y: i64) -> Option<u32> {
        let g = &self.geo;
        let ex = x * CELL_W / 1000 - g.cx;
        let k = self.columns.get(usize::try_from((ex + g.cx) / U).ok()?)?;
        if k.pu == 0 && k.pl == 0 {
            return None;
        }
        let f = self.frame(now_ms);
        let ey = y * CELL_H / 2000 - g.cy + k.shear as i64;
        let (top, bottom, meet) = (k.top as i64, k.bottom as i64, k.meet as i64);
        if ey < meet + (top - meet) * f.up / 1000 || ey > meet + (bottom - meet) * f.dn / 1000 {
            return None;
        }
        let (_, (x, y, z)) = self.on_ball(&f, ex, ey)?;
        if z <= IRIS_COS {
            return None;
        }
        let (pn, qn) = (x * 1000 / IRIS_SIN, y * 1000 / IRIS_SIN);
        Some(if self.pupil(&f, pn, qn) < 110 { 0 } else { 1 })
    }

    /// Where the iris's middle is on the grid, in square units.
    fn iris_at(&self) -> (i64, i64) {
        let g = &self.geo;
        let (gx, gy) = (self.gaze_x.x.clamp(-1000, 1000), self.gaze_y.x.clamp(-1000, 1000));
        let f = self.frame(self.last_ms);
        let _ = (gx, gy);
        let x = f.bx + g.rb * f.cpit / 1000 * f.syaw / 1000;
        let y = f.by + g.rb * f.spit / 1000;
        (Self::square(g.cx + x), Self::square(g.cy + y - x * SLANT / 1000))
    }

    /// What a click does: 0 on the V, 1 on the iris, 2 a double-click (see [`Eye::click`]).
    fn react(&mut self, kind: u32, now_ms: u64, x: i64, y: i64) {
        self.awake_at = now_ms;
        self.sleep = 0;
        self.last_click = kind;
        match kind {
            0 => {
                self.spark = 1000;
                self.fond = 1000;
                for i in 0..16u32 {
                    let a = (self.rand() % 6283) as i64;
                    let sp = 4000 + (self.rand() % 11_000) as i64;
                    let (s, c) = (sin_milli(a), cos_milli(a));
                    self.spawn(Particle {
                        alive: true,
                        x,
                        y,
                        vx: c * sp / 1000,
                        vy: s * sp / 1000 * 2 - 2500,
                        born: now_ms,
                        life: 450 + (hash(i, now_ms as u32, 3) % 550) as u64,
                        kind: 2,
                    });
                }
            }
            1 => {
                self.poke_k0 = self.poke_mult(now_ms);
                self.poke_at = now_ms;
                self.blink_from = u64::MAX;
                self.wince = 1000;
                self.flinch = 1000;
                // it looks down and away from the finger
                self.snap_until = now_ms + 1200;
                self.snap_to = (-self.gaze_x.x / 2, 700);
            }
            _ => {
                let (ix, iy) = self.iris_at();
                let dist = isqrt((x - ix) * (x - ix) + (y - iy) * (y - iy));
                let speed = 70_000;
                let travel = (dist * 1000 / speed) as u64;
                self.ripple(now_ms, x, y, speed, travel + 450);
                self.talk_at = now_ms + travel;
                self.talk_seed = self.rand();
                self.talk_seen = -1;
                self.poke_at = u64::MAX;
                self.wince = 0;
                self.snap_until = now_ms + travel.min(1500);
                self.snap_to = self.look_at(x, y);
            }
        }
    }

    /// The answer to a double-click at `now_ms`: how loud (0 to 1000) and which syllable, or
    /// `None` when it is over (or has not begun).
    fn talk(&self, now_ms: u64) -> Option<(i64, i64)> {
        if self.talk_at == u64::MAX || now_ms < self.talk_at {
            return None;
        }
        let mut t = (now_ms - self.talk_at) as i64;
        // two to nine syllables, the last one drawn out
        let n = 2 + (self.talk_seed % 8) as i64;
        for i in 0..n {
            let h = hash(self.talk_seed, i as u32, 17);
            let len = 120 + (h % 170) as i64 + if i == n - 1 { 160 } else { 0 };
            let gap = 50 + ((h >> 9) % 150) as i64;
            let loud = 550 + ((h >> 18) % 450) as i64;
            if t < len {
                let x = t * 1000 / len;
                return Some((loud * 4 * x / 1000 * (1000 - x) / 1000, i));
            }
            t -= len;
            if t < gap {
                return Some((0, i));
            }
            t -= gap;
        }
        None
    }

    /// The gaze (thousandths of the way to the edge) that looks at (`x`, `y`).
    fn look_at(&self, x: i64, y: i64) -> (i64, i64) {
        let (hw, hh) = ((self.cols as i64 * 500).max(1), (self.rows as i64 * 1000).max(1));
        (((x - hw) * 1000 / hw).clamp(-1000, 1000), ((y - hh) * 1000 / hh).clamp(-1000, 1000))
    }

    /// Moves everything on to `now_ms`. `look`: where the pointer is, as thousandths of the way
    /// from the eye to the screen's edge on each axis (clamped), or `None` to look ahead.
    pub fn advance(&mut self, now_ms: u64, look: Option<(i64, i64)>) {
        let dt = now_ms.saturating_sub(self.last_ms).min(100) as i64;
        self.last_ms = now_ms;
        let (mut tx, mut ty) = look.map_or((0, 0), |(x, y)| (x.clamp(-1000, 1000), y.clamp(-1000, 1000)));
        // a slow drift, so it is never quite still
        let t = now_ms as i64;
        tx += (vnoise(11, t * 1000 / 2600, 1 << 30) - 500) * 35 / 500;
        ty += (vnoise(23, t * 1000 / 3100, 1 << 30) - 500) * 20 / 500;
        // now and then the eye makes a tiny jump of its own, as a living one does
        if now_ms >= self.sacc_at {
            self.sacc = ((self.rand() % 120) as i64 - 60, (self.rand() % 70) as i64 - 35);
            self.sacc_at = now_ms + 2000 + (self.rand() % 4000) as u64;
        }
        tx += self.sacc.0;
        ty += self.sacc.1;
        let snapping = now_ms < self.snap_until;
        if snapping {
            (tx, ty) = self.snap_to;
        }
        // the gaze eases in and out; a snap overshoots a little and settles
        let (omega, zeta) = if snapping { (9, 420) } else { (3, 1000) };
        self.gaze_x.step(tx, omega, zeta, dt);
        self.gaze_y.step(ty, omega, zeta, dt);

        // alone for a while: the lids sink slowly; a pointer wakes it quickly
        if now_ms.saturating_sub(self.awake_at) > SLEEP_AFTER_MS {
            self.sleep = (self.sleep + dt * 1000 / 4500).min(1000);
        } else {
            self.sleep = (self.sleep - dt * 1000 / 700).max(0);
        }
        self.flinch = (self.flinch - dt * 1000 / 1300).max(0);
        self.dilate = (self.dilate - dt * 1000 / 2400).max(0);
        self.spark = (self.spark - dt * 1000 / 900).max(0);
        self.wince = (self.wince - dt * 1000 / 2600).max(0);
        self.fond = (self.fond - dt * 1000 / 3600).max(0);
        if self.poke_at != u64::MAX && now_ms.saturating_sub(self.poke_at) > POKE_MS {
            self.poke_at = u64::MAX;
        }
        // the answer to a double-click: each syllable sends a wave out of the iris
        match self.talk(now_ms) {
            Some((_, i)) if i != self.talk_seen => {
                self.talk_seen = i;
                let (ix, iy) = self.iris_at();
                self.ripple(now_ms, ix, iy, 34_000, 800);
            }
            Some(_) => {}
            None if now_ms >= self.talk_at => self.talk_at = u64::MAX,
            None => {}
        }

        // the pupil breathes a little and answers what it was told
        let breath = tri(t, 3600) - 500;
        let looking_far = self.gaze_x.x.abs().max(self.gaze_y.x.abs()) / 20;
        let p_target = 360 + breath * 50 / 500 - looking_far + 190 * smooth(self.dilate) / 1000 - 260 * smooth(self.flinch) / 1000;
        self.pupil.step(p_target.clamp(80, 620), 11, 800, dt);
        // the heart grows out of the V, stays a while, and goes back; no blinking meanwhile
        self.heart.step(if self.fond > 250 { 1000 } else { 0 }, 9, 1000, dt);
        if self.fond > 0 {
            self.next_blink = self.next_blink.max(now_ms + 700);
        }
        self.squint.step(smooth(self.wince) * 75 / 100, 8, 900, dt);

        // the lids: open, slightly lower when looking down, narrowed after a poke, shut asleep
        let down = self.gaze_y.x.max(0) * 130 / 1000;
        let lid_target = (1000 - down - 450 * self.squint.x.clamp(0, 1000) / 1000) * (1000 - self.sleep) / 1000;
        self.lid.step(lid_target.clamp(0, 1000), 9, 1000, dt);

        // blinking: slow, 4 to 9 seconds apart, sometimes twice; none in bed
        if self.sleep > 0 {
            self.next_blink = now_ms + 3000;
        }
        if now_ms >= self.next_blink && self.blink_from == u64::MAX {
            self.blink_from = now_ms;
            if self.rand() % 100 < 18 {
                self.blinks_left = 1;
            }
        }
        if self.blink_from != u64::MAX && now_ms.saturating_sub(self.blink_from) > BLINK_TOTAL_MS {
            self.blink_from = u64::MAX;
            if self.blinks_left > 0 {
                self.blinks_left -= 1;
                self.next_blink = now_ms + 160;
            } else {
                self.next_blink = now_ms + 4000 + (self.rand() % 5000) as u64;
            }
        }

        // embers rise from the brow now and then
        if now_ms >= self.next_ember {
            self.next_ember = now_ms + 220 + (self.rand() % 420) as u64;
            if self.cols > 0 && self.sleep < 800 {
                let g = self.geo;
                let (r1, r2, r3) = (self.rand(), self.rand(), self.rand());
                let x = g.cx - g.a * 85 / 100 + (r1 % 1000) as i64 * g.a * 18 / 10 / 1000;
                let y = g.cy - g.bu - g.pu - (r2 % 1000) as i64 * g.bu / 1000;
                self.spawn(Particle {
                    alive: true,
                    x: Self::square(x),
                    y: Self::square(y),
                    vx: (r3 % 3000) as i64 - 1500,
                    vy: -(2500 + (r2 % 3500) as i64),
                    born: now_ms,
                    life: 2200 + (r3 % 2400) as u64,
                    kind: 0,
                });
            }
        }
        // move and retire the particles and the waves
        for p in self.particles.iter_mut().filter(|p| p.alive) {
            if now_ms.saturating_sub(p.born) > p.life {
                p.alive = false;
                continue;
            }
            if now_ms < p.born {
                continue;
            }
            p.x += p.vx * dt / 1000;
            p.y += p.vy * dt / 1000;
            if p.kind == 1 || p.kind == 2 {
                p.vy += 14_000 * dt / 1000;
                p.vx = p.vx * (1000 - dt * 2) / 1000;
            } else {
                // embers sway as they climb
                p.vx += ((hash(p.born as u32, (now_ms / 400) as u32, 5) % 1000) as i64 - 500) * dt / 100;
                p.vx = p.vx.clamp(-2500, 2500);
            }
        }
        for r in self.ripples.iter_mut().filter(|r| r.alive) {
            if now_ms.saturating_sub(r.born) > r.life + 400 {
                r.alive = false;
            }
        }
    }

    /// The lid's multiplier from the blink in progress, 0 (shut) to 1000.
    fn blink_mult(&self, now_ms: u64) -> i64 {
        let blink = Self::curve(now_ms, self.blink_from, 1000, BLINK_CLOSE_MS, BLINK_HOLD_MS, BLINK_OPEN_MS, 0);
        blink * self.poke_mult(now_ms) / 1000
    }

    /// Lids that began to move at `from` from `k0` (1000 open): they close in `close` ms, stay at
    /// `low` for `hold`, then open in `open`.
    fn curve(now_ms: u64, from: u64, k0: i64, close: i64, hold: i64, open: i64, low: i64) -> i64 {
        if from == u64::MAX {
            return 1000;
        }
        let t = now_ms.saturating_sub(from) as i64;
        if t < close {
            let k = 1000 - smooth(t * 1000 / close);
            low + (k0 - low).max(0) * k / 1000
        } else if t < close + hold {
            low
        } else {
            low + (1000 - low) * smooth((t - close - hold) * 1000 / open) / 1000
        }
    }

    /// Poked: the lids shut at once and tight, then open slowly.
    fn poke_mult(&self, now_ms: u64) -> i64 {
        Self::curve(now_ms, self.poke_at, self.poke_k0, 70, 520, 1100, 0)
    }

    fn frame(&self, now_ms: u64) -> Frame {
        let g = &self.geo;
        // the lids in small steps, so a drift too small to see does not work out the lids again
        let lid = (self.lid.x.clamp(0, 1000) * self.blink_mult(now_ms) / 1000 + 4) / 8 * 8;
        let lid = lid.clamp(0, 1000);
        let (gx, gy) = (self.gaze_x.x.clamp(-1000, 1000), self.gaze_y.x.clamp(-1000, 1000));
        // the ball moves a little and turns to look, in small steps: a drift smaller than that
        // changes nothing
        let bx = gx * (g.a * 7 / 100) / 1000 / (U / 2) * (U / 2);
        let by = ((g.bl - g.bu) / 2 + gy * (g.bu * 8 / 100) / 1000) / (U / 2) * (U / 2);
        let (yaw, pitch) = (gx * YAW_MAX / 1000 / 16 * 16, gy * PITCH_MAX / 1000 / 16 * 16);
        let rb = g.rb.max(1);
        // talking: the V opens and shuts like a mouth, and the iris pulses
        let talk = self.talk(now_ms).map_or(0, |(l, _)| l);
        let pupil = (self.pupil.x + talk * 30 / 100).clamp(80, 700) / 12 * 12;
        let (vw, vt, va) = (300 + pupil * 22 / 100, -650, 560 + pupil * 10 / 100);
        let flare = (talk * 70 / 100).clamp(0, 1500) / 25 * 25;
        let t = now_ms as i64;
        Frame {
            t,
            up: lid,
            dn: (2 * lid - lid * lid / 1000).clamp(0, 1000),
            bx,
            by,
            syaw: sin8k(yaw),
            cyaw: cos8k(yaw),
            spit: sin8k(pitch),
            cpit: cos8k(pitch),
            inv_rb2: ((2048i64 << 32) / (rb * rb)).max(1),
            vw,
            vt,
            va,
            vth: 20 + pupil * 22 / 100,
            vlen2: (vw * vw + (va - vt) * (va - vt)).max(1),
            flare,
            // the breathing glow in steps of 1/25
            glow: (520 + tri(t, 4200) * 300 / 1000 + flare * 4 / 10) * lid / 1000 / 40 * 40,
            spark: self.spark / 40 * 40,
            heart: self.heart.x.clamp(0, 1000) / 40 * 40,
        }
    }

    /// Makes the picture for the state; calls `changed(col, row, len)` for each run of cells
    /// (on one row) that differ from the picture before.
    pub fn render(&mut self, c: &EyeColors, now_ms: u64, changed: &mut dyn FnMut(usize, usize, usize)) {
        let (cols, rows) = (self.cols, self.rows);
        if cols == 0 || rows == 0 || self.next.len() != cols * rows {
            return;
        }
        if self.pal.map(|p| p.c) != Some(*c) {
            self.make_pal(c);
            self.make_base();
        }
        let Some(pal) = self.pal else { return };
        let f = self.frame(now_ms);
        let g = self.geo;
        // the ball and the iris move and burn all the time; the rest only changes when the lids
        // or a flare do
        let key = [f.up, f.dn, f.flare, 0];
        let full = key != self.last_key;
        self.last_key = key;
        // and the iris only when it moved, the pupil changed or its flames took a step
        let iris = [f.t / FLOW_MS, f.bx, f.by, f.syaw, f.spit, f.vw, f.va, f.vth, f.spark, f.heart];
        // the ball turns at most every other picture (30 a second: plenty for text)
        let moved = iris != self.last_iris;
        let wait = !full && moved && self.ball_drawn;
        let still = !full && (!moved || wait);
        // the ball neither moved nor turned (only the iris's pulses, the pupil, the V): only
        // the iris
        let pulses = !still && !full && iris[1..5] == self.last_iris[1..5];
        self.ball_drawn = !full && !still;
        if !wait {
            self.last_iris = iris;
        }
        let live = self.live_cells(&f);
        let area = if still {
            (0, 0, 0, 0)
        } else if full {
            (g.c0, g.c1.min(cols), g.r0, g.r1.min(rows))
        } else if pulses {
            let x = f.bx + g.rb * f.cpit / 1000 * f.syaw / 1000;
            self.cells_round(x, f.by + g.rb * f.spit / 1000, g.rb * IRIS_SIN / 1000 * 112 / 100)
        } else {
            let l = self.last_live;
            (live.0.min(l.0), live.1.max(l.1), live.2.min(l.2), live.3.max(l.3))
        };
        if !still {
            self.last_live = live;
        }
        for row in area.2..area.3.min(rows) {
            for col in area.0..area.1.min(cols) {
                let at = row * cols + col;
                if !self.dynamic[at] {
                    continue;
                }
                let mut s = [0u32; 8];
                for i in 0..2 {
                    let k = self.columns[col * 2 + i];
                    for j in 0..4 {
                        let ey = row as i64 * CELL_H + U / 2 + j as i64 * U - g.cy + k.shear as i64;
                        s[j * 2 + i] = self.eye_sample(&pal, &f, &k, ey);
                    }
                }
                let (pick, cell, light) = self.make_cell(&s, self.pick[at]);
                self.pick[at] = pick;
                self.work[at] = cell;
                self.light[at] = light;
            }
        }
        if !still {
            self.bloom(area.0.saturating_sub(2), area.1 + 2, area.2.saturating_sub(1), area.3 + 1);
        }
        self.next.copy_from_slice(&self.work);
        // the eye's light on the skin round it, which breathes with the eye
        let glow = f.glow * 30 / 100;
        if glow > 0 {
            for (cell, &near) in self.next.iter_mut().zip(self.near.iter()) {
                if near > 0 && cell.ch > b' ' {
                    cell.fg = add(cell.fg, scale(pal.c.vein, near as i64 * glow / 255)) & 0xFCFCFC;
                }
            }
        }
        self.overlays(&pal, now_ms);
        for row in 0..rows {
            let mut run = usize::MAX;
            for col in 0..cols {
                let at = row * cols + col;
                if self.next[at] != self.cells[at] {
                    self.cells[at] = self.next[at];
                    if run == usize::MAX {
                        run = col;
                    }
                } else if run != usize::MAX {
                    changed(run, row, col - run);
                    run = usize::MAX;
                }
            }
            if run != usize::MAX {
                changed(run, row, cols - run);
            }
        }
    }

    /// The cells the ball and its light can reach, as (col0, col1, row0, row1).
    fn live_cells(&self, f: &Frame) -> (usize, usize, usize, usize) {
        self.cells_round(f.bx, f.by, self.geo.rb * 125 / 100)
    }

    /// The cells within `reach` of (`x`, `y`) (from the eye's middle, slanted), as (col0, col1,
    /// row0, row1).
    fn cells_round(&self, x: i64, y: i64, reach: i64) -> (usize, usize, usize, usize) {
        let g = &self.geo;
        let (x0, x1) = (g.cx + x - reach, g.cx + x + reach);
        let shear = |x: i64| (x - g.cx) * SLANT / 1000;
        let (s0, s1) = (shear(x0).min(shear(x1)), shear(x0).max(shear(x1)));
        let (y0, y1) = (g.cy + y - reach - s1, g.cy + y + reach - s0);
        let cell = |v: i64, size: i64, n: usize| (v.div_euclid(size).clamp(0, n as i64)) as usize;
        (
            cell(x0, CELL_W, self.cols),
            cell(x1, CELL_W, self.cols) + 1,
            cell(y0, CELL_H, self.rows),
            cell(y1, CELL_H, self.rows) + 1,
        )
    }

    /// The glow behind the characters in columns `c0..c1` and rows `r0..r1`: each cell's light,
    /// softened over its neighbours (two cells each way across, one up and down, as a cell is
    /// twice as tall as wide) and dimmed, like the bloom of a bright screen.
    fn bloom(&mut self, c0: usize, c1: usize, r0: usize, r1: usize) {
        let (cols, rows) = (self.cols, self.rows);
        for row in r0..r1.min(rows) {
            for col in c0..c1.min(cols) {
                let at = row * cols + col;
                let mut sum = [0u32; 3];
                let mut take = |c: usize, r: usize, w: u32| {
                    if let Some(&l) = (c < cols && r < rows).then(|| self.light.get(r * cols + c)).flatten() {
                        sum[0] += ((l >> 16) & 0xFF) * w;
                        sum[1] += ((l >> 8) & 0xFF) * w;
                        sum[2] += (l & 0xFF) * w;
                    }
                };
                take(col, row, 4);
                take(col.wrapping_sub(1), row, 2);
                take(col + 1, row, 2);
                take(col.wrapping_sub(2), row, 1);
                take(col + 2, row, 1);
                take(col, row.wrapping_sub(1), 2);
                take(col, row + 1, 2);
                let ch = |v: u32| (v as i64 * GLOW / 14 / 1000).min(255) as u32;
                self.work[at].bg = (ch(sum[0]) << 16 | ch(sum[1]) << 8 | ch(sum[2])) & 0xFCFCFC;
            }
        }
    }

    /// The skin, worked out once: every cell from its eight samples, its glow, and how close it
    /// is to the eye's light. The cells between the folds are worked out by the next picture.
    fn make_base(&mut self) {
        let Some(pal) = self.pal else { return };
        let (cols, g) = (self.cols, self.geo);
        for row in 0..self.rows {
            for col in 0..cols {
                let mut s = [0u32; 8];
                for i in 0..2 {
                    let k = self.columns[col * 2 + i];
                    for j in 0..4 {
                        let ey = row as i64 * CELL_H + U / 2 + j as i64 * U - g.cy + k.shear as i64;
                        s[j * 2 + i] = self.skin(&pal, k.ex as i64, ey);
                    }
                }
                let at = row * cols + col;
                let (pick, cell, light) = self.make_cell(&s, 0);
                self.pick[at] = pick;
                self.work[at] = cell;
                self.light[at] = light;
                // the middle of the cell: between the open lids there is no glow
                let k = self.columns[col * 2];
                let ey = row as i64 * CELL_H + CELL_H / 2 - g.cy + k.shear as i64;
                let inside = (k.pu > 0 || k.pl > 0) && ey > k.top as i64 && ey < k.bottom as i64;
                self.near[at] = if inside { 0 } else { (self.nearness(k.ex as i64, ey) * 255 / 1000) as u8 };
            }
        }
        self.bloom(0, cols, 0, self.rows);
        self.last_key = [-1; 4];
    }

    /// How close a point is to the eye, for its light: 1000 at the folds, 0 a little way out.
    fn nearness(&self, ex: i64, ey: i64) -> i64 {
        smooth(1000 - (self.shape_e(ex, ey) - 950).max(0) * 1000 / 450)
    }

    /// Which of the outlines round the eye a point is on, in thousandths: 1000 on the one through
    /// the lids' folds and their corners, more outward. The outlines are pointed like the eye:
    /// their sides are hollow (`HOLLOW`), so they meet in sharp points.
    fn shape_e(&self, ex: i64, ey: i64) -> i64 {
        let g = &self.geo;
        let nx = ex.abs() * 1000 / if ex < 0 { g.a * 92 / 100 } else { g.a * 112 / 100 }.max(1);
        let ny = ey.abs() * 1000 / if ey < 0 { g.sk_up } else { g.sk_dn }.max(1);
        let straight = nx + ny;
        let r = isqrt(nx * 1000) + isqrt(ny * 1000);
        straight + (r * r / 1000 - straight) * HOLLOW / 1000
    }

    /// The colour (with its light) of a point round the eye, at (`ex`, `ey`) from its middle.
    fn skin(&self, pal: &Pal, ex: i64, ey: i64) -> u32 {
        let g = &self.geo;
        let c = &pal.c;
        let e = self.shape_e(ex, ey);
        // the eye's own light, close to it
        let near = smooth(1000 - (e - 950).max(0) * 1000 / 450);
        let glow = scale(c.vein, near * 22 / 100);
        if let Some(col) = self.thorn(pal, ex, ey, e) {
            return add(col, scale(glow, 600));
        }
        if e >= END {
            return 0;
        }
        // how fast e grows here, for lines of an even thickness
        let d = U / 2;
        let (gx, gy) = (self.shape_e(ex + d, ey) - e, self.shape_e(ex, ey + d) - e);
        let grad = isqrt(gx * gx + gy * gy).max(1);
        let fade = smooth((END - e) * 1000 / (END - FADE));
        let mut col = 0;
        for (k, &at) in OUTLINES.iter().enumerate() {
            let off = (e - at).abs() * d / grad;
            if off >= LINE * 2 {
                continue;
            }
            let k = k as i64;
            // some lines broken in places, away from the points
            let th = atan2(&self.atan, ey * 1000 / g.sk_up.max(1), ex * 1000 / g.a.max(1));
            let seg = th * (9 + k * 3) / 1024;
            if k > 0 && cos1k(th).abs() < 900 && hash(k as u32, seg as u32, 53) % 100 < 22 {
                continue;
            }
            let line = smooth((LINE * 2 - off) * 1000 / LINE);
            let hue = mix(mix(c.vein, c.iris, 350), c.ring, k * 1000 / 7);
            col = add(col, scale(hue, line * (1000 - k * 130) / 1000 * fade / 1000));
        }
        add(col, glow)
    }

    /// A thorn of the crown at (`ex`, `ey`), on outline `e`, if there is one: sharp spikes growing
    /// out of an outline, the longest out of the eye's points, each with a lit and a dark face
    /// and a glowing edge.
    fn thorn(&self, pal: &Pal, ex: i64, ey: i64, e: i64) -> Option<u32> {
        let g = &self.geo;
        if e < THORN_BASE - 40 {
            return None;
        }
        let (nx, ny) = (ex * 1000 / g.a.max(1), ey * 1000 / if ey < 0 { g.sk_up } else { g.sk_dn }.max(1));
        let th = atan2(&self.atan, ny, nx);
        let slot = th * THORNS * 1000 / 1024;
        let j = (slot + 500).div_euclid(1000);
        let off = slot - j * 1000;
        let jj = j.rem_euclid(THORNS);
        let mid = jj * 1024 / THORNS;
        let (cs, sn) = (cos1k(mid), sin1k(mid));
        let flat = cs.abs() * cs.abs() / 1000 * cs.abs() / 1000 * cs.abs() / 1000;
        let len = 200 + (hash(jj as u32, 7, 61) % 320) as i64 + if jj & 1 == 0 { 180 } else { 0 } + flat * 1500 / 1000;
        if e >= THORN_BASE + len {
            return None;
        }
        let t = ((e - THORN_BASE) * 1000 / len).clamp(0, 1000);
        // the long ones out of the points are needles
        let half = 230 * (1000 - t) / 1000 * (1000 - flat * 55 / 100) / 1000;
        if off.abs() >= half {
            return None;
        }
        // the distance to its edge, in units: across the slot at this radius
        let r = isqrt(ex * ex + ey * ey);
        let edge = (half - off.abs()) * r * 6283 / 1024 / THORNS / 1000 / 1000;
        let side = if off < 0 { -1 } else { 1 };
        let lit = side * (-sn * LIGHT.0 + cs * LIGHT.1) / 1000;
        let shade = 100 + (lit + 1000) * 320 / 2000;
        let mut col = scale(mix(pal.skin_dark, pal.skin_lit, shade), 380);
        let w = LINE * 3 / 2;
        let line = mix(pal.c.vein, pal.c.iris, 400);
        if edge < w {
            let k = smooth((w - edge) * 1000 / w);
            col = mix(col, line, k * 90 / 100);
        }
        // a thin spine down the middle
        let spine = off.abs() * r * 6283 / 1024 / THORNS / 1000 / 1000;
        if spine < LINE {
            col = mix(col, line, smooth((LINE - spine) * 1000 / LINE) * 55 / 100);
        }
        Some(scale(col, 1000 - t * 55 / 100))
    }

    /// A sample between the lids' folds.
    fn eye_sample(&self, pal: &Pal, f: &Frame, k: &Column, ey: i64) -> u32 {
        let ex = k.ex as i64;
        if k.pu == 0 && k.pl == 0 {
            return self.skin(pal, ex, ey);
        }
        let (top, bottom, meet) = (k.top as i64, k.bottom as i64, k.meet as i64);
        let yt = meet + (top - meet) * f.up / 1000;
        let yb = meet + (bottom - meet) * f.dn / 1000;
        if ey < yt {
            let fold = top - k.pu as i64;
            if ey >= fold {
                return self.plate(pal, f, ex, yt - ey, yt - fold, true);
            }
            return self.skin(pal, ex, ey);
        }
        if ey > yb {
            let fold = bottom + k.pl as i64;
            if ey <= fold {
                return self.plate(pal, f, ex, ey - yb, fold - yb, false);
            }
            return self.skin(pal, ex, ey);
        }
        self.ball(pal, f, k, ey, yt, yb)
    }

    /// A lid: `v` from its rim towards the fold `span` away. A bright rim, then a dark lid with
    /// glowing lines that follow the rim, darker into the fold.
    fn plate(&self, pal: &Pal, f: &Frame, ex: i64, v: i64, span: i64, upper: bool) -> u32 {
        let _ = ex;
        let rim = U * 3 / 2;
        // (the breathing glow comes on top, with the skin's)
        let lit = 300 + f.flare / 5;
        if v < rim {
            let k = 1000 - v * 1000 / rim;
            let b = if upper { 620 } else { 470 } + k * 250 / 1000 + lit / 4;
            return scale(add(pal.rim, scale(pal.c.vein, lit / 3)), b);
        }
        let span = span.max(1);
        let into = v * 1000 / span;
        let mut col = scale(pal.lid_dark, 900 - into * 55 / 100);
        for (i, at) in [(0, 430), (1, 780)] {
            let off = (v - span * at / 1000).abs();
            if off < LINE * 2 {
                let k = smooth((LINE * 2 - off) * 1000 / (LINE * 2));
                col = mix(col, scale(pal.rim, 560 - i * 170 + lit / 5), k);
            }
        }
        let near = (1000 - into).max(0);
        add(col, scale(pal.c.vein, near * near / 1000 * (120 + lit / 3) / 1000))
    }

    /// A point (`ex`, `ey`) on the ball, if it is on it: the ball's normal there as the screen
    /// sees it (x right, y down, z out; thousandths), and the same point in the ball's own frame,
    /// turned with it, where the iris's middle is (0, 0, 1000).
    #[allow(clippy::type_complexity)]
    fn on_ball(&self, f: &Frame, ex: i64, ey: i64) -> Option<((i64, i64, i64), (i64, i64, i64))> {
        let rb = self.geo.rb.max(1);
        let (x, y) = (ex - f.bx, ey - f.by);
        let r2 = x * x + y * y;
        if r2 >= rb * rb {
            return None;
        }
        let idx = (((rb * rb - r2) as i128 * f.inv_rb2 as i128) >> 32).clamp(0, 4096) as usize;
        let nz = self.roots.get(idx).map_or(0, |&r| r as i64);
        let (nx, ny) = (x * 1000 / rb, y * 1000 / rb);
        // undo the turn: the yaw, then the pitch
        let x1 = (nx * f.cyaw - nz * f.syaw) / 1000;
        let z1 = (nx * f.syaw + nz * f.cyaw) / 1000;
        let y2 = (ny * f.cpit - z1 * f.spit) / 1000;
        let z2 = (ny * f.spit + z1 * f.cpit) / 1000;
        Some(((nx, ny, nz), (x1, y2, z2)))
    }

    /// The eye between the lids, at the lids' lines `yt` and `yb`: the ball in the middle,
    /// turned to look, with the iris and the V on it, in a dark socket.
    fn ball(&self, pal: &Pal, f: &Frame, k: &Column, ey: i64, yt: i64, yb: i64) -> u32 {
        let g = &self.geo;
        let ex = k.ex as i64;
        let (du, dl) = (ey - yt, yb - ey);
        // the upper lid shades the eye, deeply right under it; the lower one a little
        let sh_up = smooth(du * 1000 / (g.bu * 48 / 100).max(1));
        let sh_dn = smooth(dl * 1000 / (g.bl * 24 / 100).max(1));
        let occl = (90 + 910 * sh_up / 1000) * (560 + 440 * sh_dn / 1000) / 1000;
        let mut rgb = match self.on_ball(f, ex, ey) {
            None => {
                // the socket round the ball, dark, lit a little by it
                let (x, y) = (ex - f.bx, ey - f.by);
                let out = isqrt(x * x + y * y) - g.rb;
                let near = smooth(1000 - out * 1000 / (g.rb * 40 / 100).max(1));
                scale(add(scale(pal.ball[0], 450), scale(pal.c.vein, near * near / 1000 * 30 / 100)), occl)
            }
            Some(((nx, ny, nz), (x, y, z))) => {
                let d = Self::light(nx, ny, nz);
                let mut base = None;
                if z > IRIS_COS - 8 {
                    let (pn, qn) = (x * 1000 / IRIS_SIN, y * 1000 / IRIS_SIN);
                    let i = ((pn * pn + qn * qn) * 2048 / 1_000_000).clamp(0, 4096) as usize;
                    let s = self.roots.get(i).map_or(1000, |&r| r as i64);
                    if s < 1000 {
                        // the iris is lit like the ball, a little less
                        let lit = 640 + d * 360 / 1000;
                        // a heart glows of itself
                        let lit = lit + (1000 - lit) * f.heart / 1000;
                        base = Some(scale(self.iris(pal, f, pn, qn, s), lit));
                    }
                }
                let base = base.unwrap_or_else(|| self.sclera(pal, d, x, y, z));
                // the ball's edge glows
                let edge = (1000 - nz).max(0);
                let rim = edge * edge / 1000 * edge / 1000;
                let col = scale(add(base, scale(pal.c.vein, rim * 45 / 100)), occl);
                self.glints(pal, f, ex, ey, col)
            }
        };
        // the wet line along the lower lid catches the light
        let wet = U * 2;
        if dl < wet {
            let w = 1000 - dl * 1000 / wet;
            rgb = add(rgb, scale(pal.rim, w * w / 1000 * 70 / 100));
        }
        rgb
    }

    /// The iris at (`pn`, `qn`) thousandths of its radius from its middle, `s` out.
    fn iris(&self, pal: &Pal, f: &Frame, pn: i64, qn: i64, s: i64) -> u32 {
        let purple = mix(pal.c.vein, pal.c.iris, 450);
        let rim = self.pupil(f, pn, qn);
        if rim < 0 {
            let dark = mix(pal.c.pupil, purple, f.spark * 45 / 100);
            if f.heart == 0 {
                return dark;
            }
            // the heart: light purple at the top to red at the point, brightest inside
            let k = ((qn + 490) * 1000 / 1130).clamp(0, 1000);
            let fill = mix(pal.heart_top, pal.heart_low, k);
            let fill = add(fill, scale(pal.white, (-rim).min(200) * 250 / 200 * (1000 - k) / 1000));
            return mix(dark, fill, f.heart);
        }
        let a = atan2(&self.atan, qn, pn);
        let si = (s * 64 / 1000).clamp(0, 63);
        let ai = (a >> 2) & 255;
        let fib = self.iris_tex[(ai * 64 + si) as usize] as i64 * 1000 / 255;
        // pulses of light that run outward
        let phase = (s * 48 / 1000 - f.t / FLOW_MS).rem_euclid(32);
        let flame = self.flow_tex[(ai * 32 + phase) as usize] as i64 * 1000 / 255;
        let mut b = (300 + fib * 750 / 1000) * (780 + flame * 420 / 1000) / 1000;
        let mut col = pal.iris[si as usize];
        // the rim of the V burns white-hot (pink round a heart); a click on it lights a wide
        // purple glow round it
        let reach = (190 + f.spark * 300 / 1000) * (1000 - f.heart * 45 / 100) / 1000;
        // round a heart the iris dims, so the heart stands out
        b = b * (1000 - f.heart * 40 / 100) / 1000;
        if rim < reach {
            let glow = smooth(1000 - rim * 1000 / reach);
            let hot = mix(if rim < 60 { pal.white } else { pal.hot }, mix(pal.heart_top, pal.heart_low, 500), f.heart * 60 / 100);
            let hot = mix(hot, add(purple, scale(pal.white, 200)), f.spark * 85 / 100);
            col = mix(col, hot, glow * 85 / 100);
            b += (1100 - b) * glow / 1000;
        }
        // a flare turns the whole iris white-hot
        if f.flare > 0 {
            col = mix(col, pal.hot, f.flare * 45 / 1000);
            b += (1000 - b).max(0) * f.flare / 2500;
        }
        scale(col, b.clamp(0, 1000))
    }

    /// The pupil's edge: how far (`pn`, `qn`) is outside it, in thousandths of the iris (less
    /// than 0 inside; far away is just large): the V, turned into a heart as far as `f.heart`.
    fn pupil(&self, f: &Frame, pn: i64, qn: i64) -> i64 {
        let v = self.vee(f, pn, qn);
        if f.heart == 0 {
            return v;
        }
        v + (heart(pn, qn) - v) * f.heart / 1000
    }

    /// The V pupil at (`pn`, `qn`) thousandths of the iris from its middle: how far outside it
    /// (less than 0 inside; thousandths of the iris; far away is just large).
    fn vee(&self, f: &Frame, pn: i64, qn: i64) -> i64 {
        let x = pn.abs();
        // an arm from its top end (vw, vt) to the point (0, va), pointed at the top
        let (ax, ay) = (-f.vw, f.va - f.vt);
        let (dx, dy) = (x - f.vw, qn - f.vt);
        let t = ((dx * ax + dy * ay) * 1000 / f.vlen2).clamp(0, 1000);
        let (nx, ny) = (x - (f.vw + ax * t / 1000), qn - (f.vt + ay * t / 1000));
        let d2 = nx * nx + ny * ny;
        let th = f.vth * smooth(t * 1700 / 1000) / 1000;
        if d2 > (th + 400) * (th + 400) {
            return 400;
        }
        isqrt(d2) - th
    }

    /// The ball's light where its normal is (`nx`, `ny`, `nz`), 0 to 1000: lit from the upper
    /// left and in front, with a sheen where the light is mirrored (which stays put as it turns).
    fn light(nx: i64, ny: i64, nz: i64) -> i64 {
        let diffuse = ((nx * -420 + ny * -480 + nz * 770) / 1000).max(0);
        // half-way between the light and the eye looking at it
        let h = (nx * -223 + ny * -255 + nz * 941) / 1000;
        let sheen = (h - 925).max(0) * 1000 / 75;
        (90 + diffuse * 850 / 1000 + sheen * sheen / 1000 * 35 / 100).min(1000)
    }

    /// The white of the ball with light `d`, at (`x`, `y`, `z`) in its own frame: shaded like a
    /// ball, with rings round the iris and lines out from it that turn with it, lit round the
    /// iris.
    fn sclera(&self, pal: &Pal, d: i64, x: i64, y: i64, z: i64) -> u32 {
        let mut col = pal.ball[(d * 63 / 1000).clamp(0, 63) as usize];
        let w = 24;
        let mut line = 0;
        for ring in [560, 280, 0] {
            line = line.max(1000 - (z - ring).abs() * 1000 / w);
        }
        if z < IRIS_COS - 40 && z > -500 {
            let th = atan2(&self.atan, y, x);
            let slot = (th * 12 * 1000 / 1024).rem_euclid(1000);
            let off = slot.min(1000 - slot) * 6283 / 12_000 * isqrt(x * x + y * y) / 1000;
            line = line.max(1000 - off * 1000 / w);
        }
        if line > 0 {
            col = mix(col, scale(col, 380), line * 75 / 100);
            col = add(col, scale(pal.c.vein, line * 14 / 100));
        }
        // the iris's light spills round it
        let spill = z - (IRIS_COS - 220);
        if spill > 0 {
            let k = spill * 1000 / 220;
            col = add(col, scale(pal.c.vein, k * k / 1000 * 24 / 100));
        }
        col
    }

    /// The light mirrored on the ball (a sharp diamond, and a small one from the other side),
    /// which stays put while the ball turns under it, over `rgb`.
    fn glints(&self, pal: &Pal, f: &Frame, ex: i64, ey: i64, rgb: u32) -> u32 {
        let rb = self.geo.rb;
        let (sx, sy) = (f.bx - rb * 223 / 1000, f.by - rb * 255 / 1000);
        let (dx, dy) = ((ex - sx).abs(), (ey - sy).abs());
        let (hw, hh) = ((rb * 11 / 100).max(1), (rb * 8 / 100).max(1));
        let mut k = 0;
        if dx < hw * 2 && dy < hh * 2 {
            // a long, sharp diamond
            let n = dx * 1000 / (hw * 2) + dy * 1000 / hh;
            k = ((1000 - n) * 4).clamp(0, 1000);
        }
        let (tx, ty) = ((ex - (f.bx + rb * 42 / 100)).abs(), (ey - (f.by + rb * 38 / 100)).abs());
        let r = (rb * 4 / 100).max(1);
        if tx < r * 2 && ty < r * 2 {
            let k2 = ((1000 - tx * 1000 / (r * 2) - ty * 1000 / r) * 3).clamp(0, 1000);
            k = k.max(k2 * 60 / 100);
        }
        if k > 0 {
            mix(rgb, pal.white, k)
        } else {
            rgb
        }
    }

    /// How far character `pick` (index in `GLYPHS` plus one, 0 blank) is from the wanted ink.
    fn glyph_err(pick: u8, d: &[i64; 8]) -> i64 {
        let Some(&(_, cov)) = GLYPHS.get((pick as usize).wrapping_sub(1)) else {
            return d.iter().map(|x| x * x).sum();
        };
        (0..8).map(|i| (cov[i] as i64 * 16 - d[i]).pow(2)).sum()
    }

    /// The character (index in `GLYPHS` plus one, 0 blank) whose ink best matches `d`; `prev`
    /// is kept while it is nearly as good, so strokes do not flicker.
    fn best_glyph(d: &[i64; 8], prev: u8) -> u8 {
        let mut best = (Self::glyph_err(0, d), 0u8);
        for i in 1..=GLYPHS.len() as u8 {
            let err = Self::glyph_err(i, d);
            if err < best.0 {
                best = (err, i);
            }
        }
        if prev != best.1 && (prev as usize) <= GLYPHS.len() && Self::glyph_err(prev, d) <= best.0 + best.0 / 10 + 600 {
            return prev;
        }
        best.1
    }

    /// A text cell from its eight samples (two across, four down): an even tone is a character
    /// of the ramp, an edge or a line the character whose shape matches the samples' pattern;
    /// in the samples' colour, as bright as their light.
    fn make_cell(&self, s: &[u32; 8], prev: u8) -> (u8, Cell, u32) {
        let light = {
            let ch = |sh: u32| (s.iter().map(|&c| (c >> sh) & 0xFF).sum::<u32>() / 8) << sh;
            ch(16) | ch(8) | ch(0)
        };
        let mut d = [0i64; 8];
        let mut lum = [0i64; 8];
        let (mut tmin, mut tmax, mut sum) = (i64::MAX, 0, 0);
        for i in 0..8 {
            let l = brightest(s[i]);
            let t = self.tone[l as usize] as i64;
            lum[i] = l;
            d[i] = t * ENVELOPE[i] * 16 / 1000;
            tmin = tmin.min(t);
            tmax = tmax.max(t);
            sum += t;
        }
        if tmax < 60 {
            return (0, Cell::default(), light);
        }
        let pick = if tmax - tmin < EDGE {
            // the ramp: blank, then GLYPHS[0..RAMP]; near a step the old one stays
            let steps = RAMP as i64 + 1;
            let x = sum / 8 * steps;
            let level = (x / 1000).clamp(0, RAMP as i64) as u8;
            let frac = x % 1000;
            let near_step = (prev as i64 == level as i64 - 1 && frac < 180) || (prev as i64 == level as i64 + 1 && frac > 820);
            if near_step && (prev as usize) <= RAMP {
                prev
            } else {
                level
            }
        } else {
            Self::best_glyph(&d, prev)
        };
        let Some(&(ch, cov)) = GLYPHS.get((pick as usize).wrapping_sub(1)) else {
            return (0, Cell::default(), light);
        };
        // as bright as the light under the ink, in the colour of the light under the ink
        let (mut num, mut den, mut r, mut g, mut b) = (0, 0, 0, 0, 0);
        for i in 0..8 {
            let cv = cov[i] as i64;
            num += cv * lum[i];
            den += cv * cv;
            r += cv * ((s[i] >> 16) & 0xFF) as i64;
            g += cv * ((s[i] >> 8) & 0xFF) as i64;
            b += cv * (s[i] & 0xFF) as i64;
        }
        let m = r.max(g).max(b);
        if den == 0 || m == 0 {
            return (pick, Cell::default(), light);
        }
        let k = (num * 16 / den * GAIN / 1000).clamp(0, 255);
        let fg = ((r * k / m) << 16 | (g * k / m) << 8 | (b * k / m)) as u32 & 0xFCFCFC;
        (pick, Cell { ch, fg, bg: 0 }, light)
    }

    /// Shock waves, embers, sparks and the sleeper's z's, over the picture.
    fn overlays(&mut self, pal: &Pal, now_ms: u64) {
        let c = &pal.c;
        let (cols, rows) = (self.cols as i64, self.rows as i64);
        for i in 0..MAX_RIPPLES {
            let r = self.ripples[i];
            if !r.alive || now_ms < r.born {
                continue;
            }
            let age = (now_ms - r.born) as i64;
            if age > r.life as i64 {
                continue;
            }
            let radius = age * r.speed / 1000;
            let band = 2600;
            // bright until near its end
            let fade = ((r.life as i64 - age) * 1000 / (r.life as i64).clamp(1, 700)).min(1000);
            let (lo, hi) = ((radius - band).max(0), radius + band);
            let (lo2, hi2) = (lo * lo, hi * hi);
            // only the rows and columns the ring can reach
            let (rc0, rc1) = (((r.x - hi) / 1000).clamp(0, cols), ((r.x + hi) / 1000 + 1).clamp(0, cols));
            let (rr0, rr1) = (((r.y - hi) / 2000).clamp(0, rows), ((r.y + hi) / 2000 + 1).clamp(0, rows));
            for row in rr0..rr1 {
                for col in rc0..rc1 {
                    let (dx, dy) = (col * 1000 + 500 - r.x, row * 2000 + 1000 - r.y);
                    let d2 = dx * dx + dy * dy;
                    if d2 < lo2 || d2 > hi2 {
                        continue;
                    }
                    let off = (isqrt(d2) - radius).abs();
                    let k = (1000 - off * 1000 / band).max(0);
                    let b = k * k / 1000 * fade / 1000;
                    if b < 60 {
                        continue;
                    }
                    let wave = scale(mix(mix(c.ring, c.vein, 600), c.sclera, b / 2), 350 + b * 650 / 1000);
                    if let Some(cell) = self.next.get_mut((row * cols + col) as usize) {
                        if cell.ch > b' ' {
                            // the wave lights up what it passes
                            cell.fg = add(cell.fg, scale(wave, b * 8 / 10));
                        } else {
                            let ch = [b'.', b'\'', b':', b'+', b'*', b'o', b'O', b'@'][(b * 8 / 1001) as usize];
                            *cell = Cell { ch, fg: wave, bg: cell.bg };
                        }
                    }
                }
            }
        }
        for p in self.particles.iter().filter(|p| p.alive) {
            let age = now_ms.saturating_sub(p.born) as i64;
            let left = (1000 - age * 1000 / p.life.max(1) as i64).clamp(0, 1000);
            let (col, row) = (p.x.div_euclid(1000), p.y.div_euclid(2000));
            if col < 0 || row < 0 || col >= cols || row >= rows {
                continue;
            }
            if now_ms < p.born {
                continue;
            }
            let (ch, fg) = if p.kind == 2 {
                let purple = mix(c.vein, c.iris, 450);
                (if left > 600 { b'*' } else if left > 300 { b'+' } else { b'.' }, mix(purple, pal.white, left * 55 / 100))
            } else if p.kind == 1 {
                (if left > 600 { b'*' } else if left > 300 { b'+' } else { b'.' }, mix(c.vein, pal.white, left))
            } else {
                // embers: bright, then dimmer, then gone
                let ch = if left > 650 { b'*' } else if left > 350 { b'+' } else if left > 150 { b'.' } else { b'\'' };
                (ch, scale(mix(c.ring, mix(c.vein, c.sclera, 250), 350 + left * 65 / 100), 220 + left * 780 / 1000))
            };
            if let Some(cell) = self.next.get_mut((row * cols + col) as usize) {
                *cell = Cell { ch, fg, bg: cell.bg };
            }
        }
        // asleep: z's float up from the outer corner
        if self.sleep > 500 {
            let g = self.geo;
            let t = now_ms as i64 / 90;
            for k in 0..3i64 {
                let age = (t + k * 14) % 42;
                let x = Self::square(g.cx + g.a * 95 / 100) + age * 330 + (age * age % 7) * 120;
                let y = Self::square(g.cy - g.bu) - age * 520;
                let (col, row) = (x.div_euclid(1000), y.div_euclid(2000));
                if col < 0 || row < 0 || col >= cols || row >= rows {
                    continue;
                }
                if let Some(cell) = self.next.get_mut((row * cols + col) as usize) {
                    let ch = if age < 14 { b'z' } else { b'Z' };
                    *cell = Cell { ch, fg: scale(mix(c.ring, c.sclera, 300 + k * 150), 1000 - age * 18), bg: cell.bg };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: EyeColors = EyeColors { sclera: 0xF6EEFF, vein: 0xE03CD8, iris: 0xC49AFF, ring: 0x5A1EC8, pupil: 0x05030C };

    fn picture(e: &Eye) -> Vec<Cell> {
        (0..e.rows()).flat_map(|r| (0..e.cols()).map(move |c| (c, r))).map(|(c, r)| e.cell(c, r)).collect()
    }

    fn draw(e: &mut Eye, now: u64, look: Option<(i64, i64)>) -> usize {
        e.advance(now, look);
        let mut n = 0;
        e.render(&C, now, &mut |_, _, len| n += len);
        n
    }

    fn run(e: &mut Eye, from: u64, to: u64, look: Option<(i64, i64)>) -> u64 {
        let mut t = from;
        while t < to {
            t += FRAME_MS;
            draw(e, t, look);
        }
        t
    }

    #[test]
    fn draws_something_and_reports_changes() {
        let mut e = Eye::new(7);
        assert!(e.resize(128, 46));
        let n = draw(&mut e, 40, None);
        assert!(n > 1000, "the first picture is mostly new: {n}");
        let shown = picture(&e).iter().filter(|c| c.ch > b' ').count();
        assert!(shown > 800, "{shown} cells drawn");
        let again = draw(&mut e, 40, None);
        assert!(again < 100, "{again}");
    }

    #[test]
    fn the_characters_follow_the_edges() {
        let e = Eye::new(1);
        let light = 0xFFFFFF;
        let at = |pattern: [u32; 8]| GLYPHS.get(e.make_cell(&pattern, 0).0 as usize - 1).map(|g| g.0 as char);
        // light in the bottom quarter: an underline; in the top one: something hanging high
        assert_eq!(at([0, 0, 0, 0, 0, 0, light, light]), Some('_'));
        let top = at([light, light, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!("\"^~`'T7".contains(top), "{top}");
        // a diagonal from the lower left to the upper right
        let slash = at([0, light, 0, light, light, 0, light, 0]).unwrap();
        assert!("/7J".contains(slash), "{slash}");
        // even light: a dense character; no light: nothing
        let full = at([light; 8]).unwrap();
        assert!("@#WM8N0&".contains(full), "{full}");
        assert_eq!(e.make_cell(&[0; 8], 0).0, 0);
        // every character is plain printable ASCII
        assert!(GLYPHS.iter().all(|g| g.0.is_ascii_graphic()));
    }

    #[test]
    fn a_stroke_is_kept_while_it_is_nearly_the_best() {
        let e = Eye::new(1);
        let s = [0, 0x808080, 0, 0x808080, 0x808080, 0, 0x808080, 0];
        let (first, _, _) = e.make_cell(&s, 0);
        let near = [0, 0x787878, 0x101010, 0x808080, 0x808080, 0, 0x808080, 0x080808];
        assert_eq!(e.make_cell(&near, first).0, first);
    }

    #[test]
    fn the_pupil_is_a_v() {
        let mut e = Eye::new(7);
        e.resize(160, 56);
        run(&mut e, 0, 2500, Some((0, 0)));
        // the V: inside, two arms near the top and one point at the bottom
        let f = e.frame(2500);
        assert!(e.vee(&f, f.vw * 9 / 10, f.vt + (f.va - f.vt) / 10) < 0, "the top of an arm");
        assert!(e.vee(&f, -f.vw * 6 / 10, f.vt + (f.va - f.vt) * 4 / 10) < 0, "the other arm");
        assert!(e.vee(&f, 0, f.vt + 60) > 0, "the gap between the arms");
        assert!(e.vee(&f, 0, f.va - 30) < 0, "the point");
        assert!(e.vee(&f, f.vw + 200, 0) > 0, "outside");
        // a heart: the lobes and the point inside, the dip between the lobes and the sides out
        assert!(heart(250, -200) < 0 && heart(-250, -200) < 0 && heart(0, 600) < 0);
        assert!(heart(0, -420) > 0 && heart(600, 300) > 0 && heart(0, 700) > 0);
        // and it shows: rows of the iris with two dark gaps near the top, one near the bottom
        let (cx, cy) = (e.cols / 2, (e.geo.cy + f.by) as usize / CELL_H as usize);
        let gaps = |row: usize| {
            let line: Vec<bool> = (cx - 14..cx + 14).map(|c| e.cell(c, row).ch <= b' ').collect();
            line.windows(2).filter(|w| w[1] && !w[0]).count()
        };
        let r = (e.geo.rb * IRIS_SIN / 1000 / CELL_H) as usize;
        assert!((cy - r / 2..cy).any(|row| gaps(row) >= 2), "two arms");
        assert!((cy + r / 4..cy + r * 3 / 4).any(|row| gaps(row) == 1), "one point");
    }

    #[test]
    fn the_gaze_follows_slowly_and_smoothly() {
        let mut e = Eye::new(1);
        e.resize(100, 40);
        let mut last = e.gaze_x.x;
        let mut first_step = 0;
        let mut biggest_jump = 0;
        let mut t = 0;
        for i in 0..90 {
            t += FRAME_MS;
            e.advance(t, Some((1000, 0)));
            if i == 0 {
                first_step = e.gaze_x.x;
            }
            biggest_jump = biggest_jump.max((e.gaze_x.x - last).abs());
            last = e.gaze_x.x;
        }
        assert!(first_step < 60, "it starts gently: {first_step}");
        assert!(biggest_jump < 120, "and never jumps: {biggest_jump}");
        assert!(e.gaze_x.x > 850, "but it gets there in a couple of seconds: {}", e.gaze_x.x);
        let mut f = Eye::new(1);
        f.advance(10_000, Some((1000, 0)));
        assert!(f.gaze_x.x < 400, "{}", f.gaze_x.x);
    }

    #[test]
    fn blinks_are_slow_and_a_few_seconds_apart() {
        let mut e = Eye::new(2);
        e.resize(100, 40);
        let mut shut_from = None;
        let mut shut_to = 0;
        let mut t = 0;
        while t < 12_000 {
            t += 10;
            e.advance(t, None);
            if e.blink_mult(t) < 500 {
                shut_from.get_or_insert(t);
                shut_to = t;
            }
        }
        let from = shut_from.expect("it blinks within 12 s");
        assert!(from >= 3000, "not at once: {from}");
        assert!(shut_to - from >= 150, "a blink takes its time: {}", shut_to - from);
    }

    #[test]
    fn a_blink_covers_the_eye() {
        let mut e = Eye::new(3);
        e.resize(160, 56);
        let t = run(&mut e, 0, 1500, Some((0, 0)));
        let open = picture(&e);
        e.blink_from = t;
        run(&mut e, t, t + BLINK_CLOSE_MS as u64 + 30, Some((0, 0)));
        let shut = picture(&e);
        // the iris's bright middle is gone under the lid, and the picture shows it
        assert!(open != shut);
        let lit = |e: &Eye| e.light.iter().map(|&l| brightest(l)).sum::<i64>();
        let shut_light = lit(&e);
        let t = run(&mut e, t + 1000, t + 3000, Some((0, 0)));
        let _ = t;
        assert!(shut_light * 10 < lit(&e) * 8, "{} against {}", shut_light, lit(&e));
    }

    #[test]
    fn only_the_cells_round_the_opening_are_worked_out_each_time() {
        let mut e = Eye::new(4);
        e.resize(240, 66);
        let dynamic = e.dynamic.iter().filter(|&&d| d).count();
        assert!(dynamic * 3 < 240 * 66, "{dynamic}");
        assert!(dynamic > 1000, "{dynamic}");
    }

    #[test]
    fn every_click_does_something_and_then_calms() {
        for seed in 1..12u32 {
            for kind in 0..CLICK_KINDS {
                let mut e = Eye::new(seed);
                e.resize(128, 46);
                let t = run(&mut e, 0, 600, None);
                let calm = picture(&e);
                e.react(kind, t, 30_000, 20_000);
                assert!(e.busy(), "seed {seed}, kind {kind}: something started");
                let t = run(&mut e, t, t + 450, None);
                let during = picture(&e);
                assert!(calm.iter().zip(&during).filter(|(a, b)| a != b).count() > 30, "seed {seed}, kind {kind}: the picture changed");
                run(&mut e, t, t + 6000, None);
                assert!(!e.busy(), "seed {seed}, kind {kind}: calm again");
            }
        }
    }

    #[test]
    fn what_a_click_does_depends_on_where() {
        let mut e = Eye::new(5);
        e.resize(160, 50);
        let t = run(&mut e, 0, 800, None);
        // the press's targets: the V, the iris round it, and everything else
        let mut found = [None; 3];
        for row in 0..50i64 {
            for col in 0..160i64 {
                let (x, y) = (col * 1000 + 500, row * 2000 + 1000);
                let i = match e.hit(t, x, y) {
                    Some(0) => 0,
                    Some(1) => 1,
                    None => 2,
                    Some(_) => unreachable!(),
                };
                found[i].get_or_insert((x, y));
            }
        }
        let [Some(v), Some(iris), Some(away)] = found else { panic!("{found:?}") };
        let (ix, iy) = e.iris_at();
        assert!(e.hit(t, ix, iy).is_some(), "the iris is where it says");
        // the V turns into a heart and the eye stays open, the iris is poked (the lids shut),
        // elsewhere nothing happens
        let mut e1 = e.clone();
        e1.click(t, v.0, v.1);
        assert_eq!(e1.last_click, 0);
        assert!(e1.spark > 0);
        run(&mut e1, t, t + 700, None);
        assert!(e1.frame(t + 700).heart > 600, "a heart");
        assert!((t..t + 3000).step_by(50).all(|tt| e1.blink_mult(tt) == 1000), "the eye stays open");
        let mut e2 = e.clone();
        e2.click(t, iris.0, iris.1);
        assert_eq!(e2.last_click, 1);
        run(&mut e2, t, t + 150, None);
        assert!(e2.frame(t + 150).up < 100, "poked: the lids are shut");
        let mut e3 = e.clone();
        e3.click(t, away.0, away.1);
        run(&mut e3, t, t + DOUBLE_MS + 100, None);
        assert_eq!(e3.last_click, CLICK_KINDS, "nothing");
        // a double-click: a pulse runs to the iris, which answers in waves of its own
        let mut e4 = e.clone();
        e4.click(t, away.0, away.1);
        e4.click(t + 200, away.0, away.1);
        assert_eq!(e4.last_click, 2);
        assert!(e4.talk_at > t);
        let arrive = e4.talk_at;
        let waves = |e: &Eye| e.ripples.iter().filter(|r| r.alive).count();
        run(&mut e4, t + 200, arrive.saturating_sub(20).max(t + 200), None);
        assert_eq!(waves(&e4), 1, "only the pulse on its way");
        let before = e4.frame(arrive).vw;
        let mut louder = false;
        let mut tt = arrive;
        while tt < arrive + 1500 {
            tt += FRAME_MS;
            e4.advance(tt, None);
            louder |= e4.frame(tt).vw > before + 20;
        }
        assert!(louder, "the V opens as it talks");
        assert!(e4.talk_seen >= 3, "several syllables");
    }

    #[test]
    fn a_new_poke_goes_on_from_where_the_lids_are_and_talk_varies() {
        let mut e = Eye::new(3);
        e.resize(160, 50);
        let t = run(&mut e, 0, 800, None);
        let (ix, iy) = e.iris_at();
        e.react(1, t, ix, iy);
        // poked again while the lids open: they never jump open, they shut from there
        for at in [t + 300, t + 900, t + 1300] {
            run(&mut e, at - 200, at, None);
            let before = e.blink_mult(at);
            e.react(1, at, ix, iy);
            let mut last = before;
            for dt in (FRAME_MS..200).step_by(FRAME_MS as usize) {
                let now = e.blink_mult(at + dt);
                assert!(now <= last + 2, "poke at {at}: {now} after {last}");
                last = now;
            }
        }
        // and talking says a different number of things each time
        let counts: Vec<i64> = (0..40u32)
            .map(|seed| {
                e.talk_seed = seed.wrapping_mul(2_654_435_761);
                e.talk_at = 0;
                (0..6000).step_by(10).filter_map(|t| e.talk(t)).map(|(_, i)| i).max().unwrap_or(0) + 1
            })
            .collect();
        assert!(counts.iter().min() != counts.iter().max(), "{counts:?}");
    }

    #[test]
    fn works_at_any_size() {
        for (c, r) in [(0, 0), (1, 1), (20, 6), (300, 120), (3, 100), (2000, 2)] {
            let mut e = Eye::new(9);
            assert!(e.resize(c, r));
            let mut t = run(&mut e, 0, 400, Some((500, -500)));
            for _ in 0..6 {
                e.click(t, (c as i64) * 300, (r as i64) * 900);
                t = run(&mut e, t, t + 300, Some((-1000, 1000)));
            }
            assert_eq!(e.cell(c + 5, r + 5), Cell::default());
        }
    }

    #[test]
    fn falls_asleep_when_left_alone_and_wakes_on_a_pointer() {
        let mut e = Eye::new(5);
        e.resize(128, 46);
        draw(&mut e, 40, None);
        let lit = |e: &Eye| e.light.iter().map(|&l| brightest(l)).sum::<i64>();
        let open = lit(&e);
        let t = run(&mut e, 40, SLEEP_AFTER_MS + 9000, None);
        assert!(e.asleep(), "{}", e.sleep);
        let shut = lit(&e);
        assert!(shut * 10 < open * 8, "a shut eye is darker: {shut} against {open}");
        e.wake(t);
        run(&mut e, t, t + 3000, None);
        assert!(!e.asleep() && e.sleep == 0, "{}", e.sleep);
    }

    #[test]
    fn numbers() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0), 0);
        assert_eq!(mix(0x000000, 0xFFFFFF, 1000), 0xFFFFFF);
        assert_eq!(mix(0x102030, 0x102030, 500), 0x102030);
        assert_eq!(add(0xF01010, 0x302020), 0xFF3030);
        assert!(smooth(500) == 500 && smooth(0) == 0 && smooth(1000) == 1000);
        assert!((sin_milli(1571) - 1000).abs() < 30 && cos_milli(0) > 950 && sin_milli(4712) < -950);
        let e = Eye::new(1);
        for (y, x, want) in [(0, 100, 0), (100, 100, 128), (100, 0, 256), (0, -100, 512), (-100, 0, 768), (-1, 1000, 1024)] {
            let got = atan2(&e.atan, y, x);
            assert!((got - want).rem_euclid(1024).min((want - got).rem_euclid(1024)) <= 1, "{y},{x}: {got}");
        }
        // tan(22.5 degrees) is 0.414: 1/16 of a turn is 64
        assert!((atan2(&e.atan, 414, 1000) - 64).abs() <= 1);
    }

    #[test]
    fn springs_settle_without_jumping() {
        let mut s = Spring::default();
        let mut prev = 0;
        for _ in 0..200 {
            s.step(1000, 3, 1000, 33);
            assert!(s.x >= prev, "critically damped never goes back");
            assert!(s.x - prev < 100);
            prev = s.x;
        }
        assert!(s.x > 990 && s.x <= 1010, "{}", s.x);
        let mut b = Spring::default();
        let peak = (0..200)
            .map(|_| {
                b.step(1000, 9, 420, 33);
                b.x
            })
            .max()
            .unwrap();
        assert!(peak > 1000 && peak < 1400, "an underdamped one overshoots a little: {peak}");
    }

    /// Pictures for a look by eye: `EYE_SHOTS=<folder> cargo test -- --ignored eye_shots` writes
    /// each moment as `<name>.cells` (cols and rows as u16, then per cell the character, the
    /// colour and the glow as R, G, B) for a script to draw with the 8x16 font, and the light
    /// before it became characters as `<name>.ppm`; it prints how long a picture takes.
    #[test]
    #[ignore]
    fn eye_shots() {
        let Some(dir) = std::env::var_os("EYE_SHOTS") else { return };
        let (cols, rows) = (240usize, 66usize);
        let save = |e: &Eye, name: &str| {
            let mut out = std::vec::Vec::new();
            out.extend_from_slice(&(cols as u16).to_le_bytes());
            out.extend_from_slice(&(rows as u16).to_le_bytes());
            for r in 0..rows {
                for c in 0..cols {
                    let cell = e.cell(c, r);
                    let (f, b) = (cell.fg, cell.bg);
                    out.extend_from_slice(&[cell.ch, (f >> 16) as u8, (f >> 8) as u8, f as u8, (b >> 16) as u8, (b >> 8) as u8, b as u8]);
                }
            }
            std::fs::write(std::path::Path::new(&dir).join(std::format!("{name}.cells")), out).unwrap();
            // and the light itself, one pixel a sample, before it is turned into characters
            let (w, h) = (cols * 2, rows * 4);
            let mut ppm = std::format!("P6 {w} {h} 255\n").into_bytes();
            let pal = e.pal.unwrap();
            let f = e.frame(e.last_ms);
            for sy in 0..h {
                for sx in 0..w {
                    let k = e.columns[sx];
                    let ey = sy as i64 * U + U / 2 - e.geo.cy + k.shear as i64;
                    let (col, row) = (sx / 2, sy / 4);
                    let rgb = if e.dynamic[row * cols + col] { e.eye_sample(&pal, &f, &k, ey) } else { e.skin(&pal, k.ex as i64, ey) };
                    ppm.extend_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                }
            }
            std::fs::write(std::path::Path::new(&dir).join(std::format!("{name}.ppm")), ppm).unwrap();
        };
        let mut e = Eye::new(7);
        e.resize(cols, rows);
        let start = std::time::Instant::now();
        let t = run(&mut e, 0, 3000, Some((0, 0)));
        std::println!("{} us a picture", start.elapsed().as_micros() / (3000 / FRAME_MS as u128));
        let (mut cells, mut frames, mut tt) = (0, 0, t);
        while tt < t + 2000 {
            tt += FRAME_MS;
            e.advance(tt, Some((0, 0)));
            let mut n = 0;
            e.render(&C, tt, &mut |_, _, len| n += len);
            cells += n;
            frames += 1;
        }
        std::println!("{} cells change a picture", cells / frames);
        save(&e, "1-ahead");
        let t = run(&mut e, t, t + 1500, Some((900, -600)));
        save(&e, "2-up-right");
        let t = run(&mut e, t, t + 1500, Some((-800, 700)));
        save(&e, "3-down-left");
        e.blink_from = t;
        let t = run(&mut e, t, t + 200, Some((-800, 700)));
        save(&e, "4-blink");
        for kind in 0..CLICK_KINDS {
            let t0 = run(&mut e, t + kind as u64 * 5000, t + kind as u64 * 5000 + 3000, Some((0, 0)));
            e.react(kind, t0, 160_000, 40_000);
            let wait = if kind == 2 { e.talk_at - t0 + 300 } else { [900, 150][kind as usize] };
            run(&mut e, t0, t0 + wait, Some((0, 0)));
            save(&e, &std::format!("5-click{kind}"));
        }
        let t = run(&mut e, t + 30_000, t + 30_000 + SLEEP_AFTER_MS + 6000, None);
        let _ = t;
        save(&e, "6-asleep");
    }
}
