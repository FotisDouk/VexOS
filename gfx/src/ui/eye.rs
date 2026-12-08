//! The eye: an animated wallpaper made of text characters (`theme wallpaper eye`).
//!
//! A dragon's eye drawn as coloured ASCII art: a slanted almond between scaled lids with a
//! spiked brow, a glossy ball shaded in 3D, an iris of burning fibres, a pupil in the shape of a
//! V (VexOS's letter) that glows at its rim, a glow in the air round the eye and embers rising
//! from it. Everything moves smoothly: the gaze, the lids, the pupil and the glow are springs,
//! so they ease in and out. The eye follows a point (the mouse) slowly, blinks slowly, falls
//! asleep when left alone, and answers a click in one of six ways (see [`Eye::click`]).
//!
//! [`Eye`] holds the state and makes the cells; the desktop draws them with the 8x16 font in the
//! colours of [`EyeColors`] (the theme's `eye.*` settings). A cell's colour changes smoothly
//! with its brightness and its character with its density, which together give the shading.
//! Only integers are used (lengths in thousandths of a cell, so a cell is 1000 wide and 2000
//! tall), and nothing panics.

use alloc::vec::Vec;

/// The colours of the eye as `0x00RRGGBB`; the theme's `eye.sclera`, `eye.vein`, `eye.iris`,
/// `eye.ring` and `eye.pupil`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EyeColors {
    /// The brightest light: the gloss, the white-hot rim of the pupil, the lit part of the ball.
    pub sclera: u32,
    /// The glow: the brow, the veins, the embers and the shock waves.
    pub vein: u32,
    /// The middle of the iris.
    pub iris: u32,
    /// The outer iris, the lids and the scales.
    pub ring: u32,
    /// The V in the iris.
    pub pupil: u32,
}

/// One text cell: the character and its colour (the background is the desktop's black).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cell {
    pub ch: u8,
    pub fg: u32,
}

/// The characters from empty to full.
const RAMP: &[u8; 16] = b" .'`,:;-~+=*o%#@";
/// Milliseconds between two pictures (60 a second).
pub const FRAME_MS: u64 = 16;
/// Left alone this long (no pointer movement, no click) it falls asleep.
pub const SLEEP_AFTER_MS: u64 = 60_000;
/// How many ways a click can go.
pub const CLICK_KINDS: u32 = 6;

/// A 4x4 ordered-dither matrix: gradients come out as even patterns, not noise.
const BAYER: [i64; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

const MAX_PARTICLES: usize = 56;
const MAX_RIPPLES: usize = 3;

const BLINK_CLOSE_MS: i64 = 260;
const BLINK_HOLD_MS: i64 = 70;
const BLINK_OPEN_MS: i64 = 470;
const BLINK_TOTAL_MS: u64 = (BLINK_CLOSE_MS + BLINK_HOLD_MS + BLINK_OPEN_MS) as u64 + 20;

// --- numbers ---

fn isqrt(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    // Newton's method from a power of two above the root
    let mut r = 1i64 << (64 - n.leading_zeros()).div_ceil(2);
    loop {
        let next = (r + n / r) / 2;
        if next >= r {
            return r;
        }
        r = next;
    }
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

/// Smooth noise 0..1000 along `x` (thousandths of a step): the same for the same `x` and `seed`.
fn vnoise(seed: u32, x: i64) -> i64 {
    let i = x.div_euclid(1000);
    let f = x.rem_euclid(1000);
    let a = (hash(seed, i as u32, 1) % 1000) as i64;
    let b = (hash(seed, (i + 1) as u32, 1) % 1000) as i64;
    a + (b - a) * smooth(f) / 1000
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

/// An angle round (`p`, `q`) as 0 to 3999 that grows with the angle (not its true size, but in
/// order, which is all the fibres need).
fn pseudo_angle(p: i64, q: i64) -> i64 {
    let (ap, aq) = (p.abs(), q.abs());
    let d = ap + aq;
    if d == 0 {
        return 0;
    }
    let t = aq * 1000 / d;
    match (p >= 0, q >= 0) {
        (true, true) => t,
        (false, true) => 2000 - t,
        (false, false) => 2000 + t,
        (true, false) => 4000 - t,
    }
    .clamp(0, 3999)
}

/// Sine of `a` thousandths of a radian, in thousandths (a parabola: plenty for scattering sparks).
fn sin_milli(a: i64) -> i64 {
    let a = a.rem_euclid(6283);
    let (x, sign) = if a > 3141 { (a - 3141, -1) } else { (a, 1) };
    sign * (4 * x * (3141 - x) * 1000 / (3141 * 3141)).min(1000)
}

fn cos_milli(a: i64) -> i64 {
    sin_milli(a + 1571)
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

    /// Gives it a push of `dv` (thousandths a second).
    fn kick(&mut self, dv: i64) {
        self.vf += dv * 1000;
        self.v = self.vf / 1000;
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
    /// 0 ember, 1 spark.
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

pub struct Eye {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    next: Vec<Cell>,
    tone: Vec<u16>,
    gaze_x: Spring,
    gaze_y: Spring,
    lid: Spring,
    pupil: Spring,
    flare: Spring,
    squint: Spring,
    /// 0 to 1000 and falling: what the last click set.
    flinch: i64,
    dilate: i64,
    glare: i64,
    bloom: i64,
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
        Eye {
            cols: 0,
            rows: 0,
            cells: Vec::new(),
            next: Vec::new(),
            tone: Vec::new(),
            gaze_x: Spring::default(),
            gaze_y: Spring::default(),
            lid: Spring::at(1000),
            pupil: Spring::at(360),
            flare: Spring::default(),
            squint: Spring::default(),
            flinch: 0,
            dilate: 0,
            glare: 0,
            bloom: 0,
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
        let n = cols.saturating_mul(rows);
        self.cells = Vec::new();
        self.next = Vec::new();
        self.tone = Vec::new();
        self.cols = 0;
        self.rows = 0;
        if n == 0 {
            return true;
        }
        if n > 1 << 20 || self.cells.try_reserve_exact(n).is_err() || self.next.try_reserve_exact(n).is_err() || self.tone.try_reserve_exact(n).is_err() {
            self.cells = Vec::new();
            self.next = Vec::new();
            self.tone = Vec::new();
            return false;
        }
        self.cells.resize(n, Cell::default());
        self.next.resize(n, Cell::default());
        self.tone.resize(n, 0);
        self.cols = cols;
        self.rows = rows;
        true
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
            || self.glare > 0
            || self.bloom > 0
            || self.ripples.iter().any(|r| r.alive)
            || self.particles.iter().any(|p| p.alive && p.kind == 1)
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

    /// A click at (`x`, `y`) in the grid's square units (`x` = column * 1000, `y` = row * 2000).
    /// The eye answers in one of six ways, never the same twice in a row:
    /// 0 it flinches (the V narrows to a slit and the iris flares), 1 a shock wave runs out from
    /// the click, 2 embers burst from the eye, 3 the pupil blooms wide with a soft double wave,
    /// 4 it glares (the lids narrow, the brow spikes rise, the iris burns white-hot), 5 it
    /// snaps its gaze to the click with a bounce.
    pub fn click(&mut self, now_ms: u64, x: i64, y: i64) {
        self.awake_at = now_ms;
        self.sleep = 0;
        let kind = (self.last_click.min(CLICK_KINDS - 1) + 1 + self.rand() % (CLICK_KINDS - 1)) % CLICK_KINDS;
        self.last_click = kind;
        let (cx, cy) = (self.cols as i64 * 500, self.rows as i64 * 1000);
        match kind {
            0 => {
                self.flinch = 1000;
                self.flare.kick(4000);
                self.blink_from = u64::MAX;
            }
            1 => {
                self.ripple(now_ms, x, y, 62_000, 1500);
                self.snap_until = now_ms + 700;
                self.snap_to = self.look_at(x, y);
            }
            2 => {
                for i in 0..28u32 {
                    let a = (self.rand() % 6283) as i64;
                    let sp = 5000 + (self.rand() % 14_000) as i64;
                    let (s, c) = (sin_milli(a), cos_milli(a));
                    self.spawn(Particle {
                        alive: true,
                        x: cx + c * 3,
                        y: cy + s * 2,
                        vx: c * sp / 1000,
                        vy: s * sp / 1000 - 3000,
                        born: now_ms,
                        life: 900 + (hash(i, now_ms as u32, 3) % 900) as u64,
                        kind: 1,
                    });
                }
                self.flare.kick(2500);
            }
            3 => {
                self.dilate = 1000;
                self.bloom = 1000;
                self.ripple(now_ms, cx, cy, 30_000, 1900);
                self.ripple(now_ms + 260, cx, cy, 30_000, 1900);
            }
            4 => {
                self.glare = 1000;
                self.flare.kick(3000);
            }
            _ => {
                self.snap_until = now_ms + 1300;
                self.snap_to = self.look_at(x, y);
                self.ripple(now_ms, x, y, 36_000, 900);
            }
        }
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
        tx += (vnoise(11, t * 1000 / 2600) - 500) * 70 / 500;
        ty += (vnoise(23, t * 1000 / 3100) - 500) * 40 / 500;
        // now and then the eye makes a tiny jump of its own, as a living one does
        if now_ms >= self.sacc_at {
            self.sacc = ((self.rand() % 160) as i64 - 80, (self.rand() % 100) as i64 - 50);
            self.sacc_at = now_ms + 1200 + (self.rand() % 2800) as u64;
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
        self.glare = (self.glare - dt * 1000 / 1900).max(0);
        self.bloom = (self.bloom - dt * 1000 / 1700).max(0);

        // the pupil breathes a little and answers what it was told
        let breath = tri(t, 3600) - 500;
        let looking_far = self.gaze_x.x.abs().max(self.gaze_y.x.abs()) / 20;
        let p_target = 360 + breath * 50 / 500 - looking_far + 190 * smooth(self.dilate) / 1000 - 330 * smooth(self.flinch) / 1000;
        self.pupil.step(p_target.clamp(110, 620), 11, 800, dt);
        self.flare.step(smooth(self.glare.max(self.bloom / 2)), 7, 600, dt);
        self.squint.step(smooth(self.glare), 8, 900, dt);

        // the lids: open, slightly lower when looking down, narrowed by a glare, shut when asleep
        let down = self.gaze_y.x.max(0) * 130 / 1000;
        let lid_target = (1000 - down - 520 * self.squint.x.clamp(0, 1000) / 1000) * (1000 - self.sleep * 960 / 1000) / 1000;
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

        // embers rise now and then
        if now_ms >= self.next_ember {
            self.next_ember = now_ms + 260 + (self.rand() % 500) as u64;
            if self.cols > 0 && self.sleep < 800 {
                let (cx, cy) = (self.cols as i64 * 500, self.rows as i64 * 1000);
                let wa = self.geometry().wa_r;
                let (r1, r2, r3) = (self.rand(), self.rand(), self.rand());
                self.spawn(Particle {
                    alive: true,
                    x: cx + (r1 % 2000) as i64 * wa / 1000 - wa + wa / 6,
                    y: cy - (r2 % 1500) as i64 * 5 - 3000,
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
            p.x += p.vx * dt / 1000;
            p.y += p.vy * dt / 1000;
            if p.kind == 1 {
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
        if self.blink_from == u64::MAX {
            return 1000;
        }
        let t = now_ms.saturating_sub(self.blink_from) as i64;
        if t < BLINK_CLOSE_MS {
            1000 - smooth(t * 1000 / BLINK_CLOSE_MS)
        } else if t < BLINK_CLOSE_MS + BLINK_HOLD_MS {
            0
        } else {
            smooth((t - BLINK_CLOSE_MS - BLINK_HOLD_MS) * 1000 / BLINK_OPEN_MS)
        }
    }

    /// Makes the picture for the state; calls `changed(col, row, len)` for each run of cells
    /// (on one row) that differ from the picture before.
    pub fn render(&mut self, c: &EyeColors, now_ms: u64, changed: &mut dyn FnMut(usize, usize, usize)) {
        let (cols, rows) = (self.cols, self.rows);
        if cols == 0 || rows == 0 || self.next.len() != cols * rows {
            return;
        }
        let mut g = self.geometry();
        g.lid = g.lid * self.blink_mult(now_ms) / 1000;
        let frame = now_ms as i64;
        // only this part of the grid can hold the eye; the rest is empty but for the overlays
        let half_cols = (g.wa_r * 17 / 10 / 1000 + 4) as usize;
        let half_rows = ((g.ha * 25 / 10 + g.wa_r * 4 / 10) / 2000 + 4) as usize;
        let (mid_c, mid_r) = (cols / 2, rows / 2);
        let (c0, c1) = (mid_c.saturating_sub(half_cols), (mid_c + half_cols).min(cols));
        let (r0, r1) = (mid_r.saturating_sub(half_rows), (mid_r + half_rows).min(rows));
        for row in 0..rows {
            for col in 0..cols {
                let cell = if (c0..c1).contains(&col) && (r0..r1).contains(&row) {
                    self.pixel(&g, c, col as i64, row as i64, frame)
                } else {
                    Cell::default()
                };
                self.next[row * cols + col] = cell;
            }
        }
        self.edges(c, (c0, c1, r0, r1));
        self.overlays(c, now_ms);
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

    /// Sharpens the picture the way ASCII artists do: where the tone changes fast (the rim of the
    /// pupil, the lids, the highlights, the edge of the iris), the bright cell on the edge gets a
    /// stroke that follows it (`|`, `-`, `/` or `\`) instead of a letter picked by brightness.
    fn edges(&mut self, c: &EyeColors, (c0, c1, r0, r1): (usize, usize, usize, usize)) {
        let cols = self.cols;
        for (i, cell) in self.next.iter().enumerate() {
            let level = if cell.ch == 0 { 0 } else { RAMP.iter().position(|&x| x == cell.ch).unwrap_or(8) as i64 };
            let lum = ((cell.fg >> 16) & 0xFF).max((cell.fg >> 8) & 0xFF).max(cell.fg & 0xFF) as i64;
            self.tone[i] = (level * lum).min(65_535) as u16;
        }
        for row in r0.max(1)..r1.min(self.rows.saturating_sub(1)) {
            for col in c0.max(1)..c1.min(cols.saturating_sub(1)) {
                let at = row * cols + col;
                let cell = self.next[at];
                // only the plain shaded cells; the brow's own strokes and the like stay
                if cell.ch == 0 || !RAMP.contains(&cell.ch) {
                    continue;
                }
                let t = |i: usize| self.tone[i] as i64;
                let (l, rt, up, dn) = (t(at - 1), t(at + 1), t(at - cols), t(at + cols));
                let (gx, gy) = (rt - l, (dn - up) / 2);
                let (ax, ay) = (gx.abs(), gy.abs());
                if ax.max(ay) < 1500 || t(at) * 4 < l + rt + up + dn {
                    continue;
                }
                let ch = if ax > 2 * ay {
                    b'|'
                } else if ay > 2 * ax {
                    b'-'
                } else if (gx > 0) == (gy > 0) {
                    b'/'
                } else {
                    b'\\'
                };
                self.next[at] = Cell { ch, fg: mix(cell.fg, c.sclera, 220) };
            }
        }
    }

    /// Shock waves, embers and sparks, over the picture.
    fn overlays(&mut self, c: &EyeColors, now_ms: u64) {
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
            let fade = 1000 - age * 1000 / r.life as i64;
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
                    let ch = RAMP[(2 + b * 12 / 1000).clamp(2, 15) as usize];
                    let rgb = scale(mix(mix(c.ring, c.vein, 600), c.sclera, b * 5 / 10), 350 + b * 650 / 1000);
                    let at = (row * cols + col) as usize;
                    if let Some(cell) = self.next.get_mut(at) {
                        if cell.ch <= b' ' || ch > cell.ch {
                            *cell = Cell { ch, fg: rgb };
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
            let (ch, fg) = if p.kind == 1 {
                (if left > 600 { b'*' } else if left > 300 { b'+' } else { b'.' }, mix(c.vein, c.sclera, left))
            } else {
                // embers: bright, then dimmer, then gone
                let ch = if left > 650 { b'*' } else if left > 350 { b'+' } else if left > 150 { b'.' } else { b'\'' };
                (ch, scale(mix(c.ring, c.vein, 400 + left / 2), 200 + left * 800 / 1000))
            };
            if let Some(cell) = self.next.get_mut((row * cols + col) as usize) {
                *cell = Cell { ch, fg };
            }
        }
    }

    fn geometry(&self) -> Geometry {
        let (cols, rows) = (self.cols as i64, self.rows as i64);
        // a cell is 1000 wide and 2000 tall, so the half height is rows * 1000
        let rb = (cols * 200).min(rows * 540).max(1000);
        let ha = rb * 80 / 100;
        let wa = rb * 165 / 100;
        let (gx, gy) = (self.gaze_x.x.clamp(-1000, 1000), self.gaze_y.x.clamp(-1000, 1000));
        let reach = gx.abs().max(gy.abs());
        let ri = (rb * 62 / 100 * (1000 - 220 * reach / 1000) / 1000).max(1);
        Geometry {
            cx: cols * 500,
            cy: rows * 1000,
            rb,
            wa_l: wa * 82 / 100,
            wa_r: wa * 122 / 100,
            ha,
            ri,
            icx: gx * rb * 520 / 1_000_000,
            icy: gy * rb * 300 / 1_000_000,
            gx_abs: gx.abs(),
            pupil: self.pupil.x,
            lid: self.lid.x.clamp(0, 1000),
            squint: self.squint.x.clamp(0, 1000),
            flare: self.flare.x.clamp(0, 1500),
            sleep: self.sleep,
        }
    }

    /// The cell at (`col`, `row`).
    fn pixel(&self, g: &Geometry, c: &EyeColors, col: i64, row: i64, frame: i64) -> Cell {
        let u = col * 1000 + 500 - g.cx;
        let v = row * 2000 + 1000 - g.cy;
        // the eye is slanted: its outer corner (on the right) is raised
        let u2 = (u * 978 - v * 208) / 1000;
        let v2 = (u * 208 + v * 978) / 1000;
        let wa = if u2 >= 0 { g.wa_r } else { g.wa_l };
        let x2 = (u2 * u2 * 1000 / (wa * wa)).min(4000);
        let curve = (1000 - x2).max(0);
        let up = g.ha * g.lid / 1000 * curve / 1000;
        let down = g.ha * (350 + 650 * g.lid / 1000) / 1000 * 62 / 100 * curve / 1000;
        let inside = curve > 0 && v2 >= -up && v2 <= down;
        let dither = (hash(col as u32, row as u32, 0x51) % 1000) as i64;
        let bayer = BAYER[((row & 3) * 4 + (col & 3)) as usize] * 1000 / 16;

        if !inside {
            return self.surround(g, c, col, row, [u2, v2, wa, x2, curve, up, down, dither], frame);
        }
        // between the lids
        let edge = (v2 + up).min(down - v2);
        if edge < 1250 {
            // the rim of the lid: a bright line that glows with the flare
            let top = v2 < 0;
            let b = (620 + g.flare / 3 + (vnoise(9, col * 600 + frame / 5) - 500) / 3).clamp(300, 1000);
            let ch = if top { RAMP[(11 + b * 4 / 1000).clamp(11, 15) as usize] } else { b'-' };
            let rim = mix(c.ring, c.vein, 520 + g.flare / 4);
            let rim = if top { rim } else { mix(rim, c.sclera, 380) };
            return Cell { ch, fg: scale(rim, 450 + b * 550 / 1000) };
        }
        // the ball: how much it faces us, and how deep in the shadow of the lids it is
        let r2 = u * u + v * v;
        let z = isqrt((g.rb * g.rb - r2).max(0));
        let shade = z * 1000 / g.rb;
        let occl = (620 + (edge - 1250).min(3500) * 380 / 3500).clamp(620, 1000);
        // the iris, a little narrower when it looks sideways
        let stretch = 1000 + 260 * g.gx_abs / 1000;
        let (p, q) = ((u - g.icx) * stretch / 1000, v - g.icy);
        let ri = g.ri;
        let rr = isqrt((p * p + q * q) * 1_000_000 / (g.ri * g.ri));
        // from here on the iris is a unit disc: thousandths of its radius
        let (p, q) = (p * 1000 / ri, q * 1000 / ri);
        let (mut b, mut colour) = if rr <= 1000 {
            let (b, colour) = self.iris(g, c, p, q, rr, shade, frame);
            if b < 0 {
                // the pupil: the void keeps its own colour
                return Cell { ch: b'@', fg: c.pupil };
            }
            (b, colour)
        } else {
            self.white(g, c, col, row, shade, rr, u2, v2, frame)
        };
        b = b * occl / 1000;
        // the gloss: a big soft highlight upper left and a small one lower right, fixed in the
        // light, not in the eye
        let spec = {
            let (sx, sy) = (u + g.rb * 300 / 1000, v + g.rb * 360 / 1000);
            let rad = (g.rb * 190 / 1000).max(1);
            let k = (1000 - ((sx * sx + sy * sy) * 1000 / (rad * rad)).min(1000)).max(0);
            let (tx, ty) = (u - g.rb * 330 / 1000, v - g.rb * 300 / 1000);
            let r2s = (g.rb * 70 / 1000).max(1);
            let k2 = (1000 - ((tx * tx + ty * ty) * 1000 / (r2s * r2s)).min(1000)).max(0);
            let (wx, wy) = ((u - g.rb * 270 / 1000).abs(), (v + g.rb * 200 / 1000).abs());
            let k3 = ((1000 - wx * 1000 / (g.rb * 150 / 1000).max(1)).max(0) * (1000 - wy * 1000 / (g.rb * 28 / 1000).max(1)).max(0) / 1000) * 550 / 1000;
            (k * k / 1000 * 900 / 1000).max(k2 * k2 / 1000 * 600 / 1000).max(k3)
        };
        if spec > 40 {
            colour = mix(colour, mix(c.sclera, 0xFFFFFF, 550), spec * 85 / 100);
            b = b.max(spec);
        }
        let b = b.clamp(0, 1000);
        // thin letters look dim, so the middle tones are pushed towards the dense ones
        let dense = (b + 1000 - (1000 - b) * (1000 - b) / 1000) / 2;
        let level = ((dense * 15 + bayer * 9 / 10) / 1000).clamp(1, 15) as usize;
        Cell { ch: RAMP[level], fg: scale(colour, 480 + b * 520 / 1000) }
    }

    /// The iris: brightness (or -1 for the pupil) and colour. Hot near the pupil, burning
    /// fibres, a dark limbal ring.
    #[allow(clippy::too_many_arguments)]
    fn iris(&self, g: &Geometry, c: &EyeColors, p: i64, q: i64, rr: i64, shade: i64, frame: i64) -> (i64, u32) {
        // the V: two arms that meet below, tapering; the glow runs along its rim
        let ps = g.pupil;
        let along = ((ps - q).clamp(-2 * ps, 2 * ps)) / 2;
        let taper = 100 + (ps - q).clamp(0, 2 * ps) * 85 / (2 * ps).max(1);
        let dist = (p.abs() - along).abs();
        let in_band = q >= -ps - 40 && q <= ps + 80;
        if in_band && dist <= taper {
            return (-1, c.pupil);
        }
        let rim = if in_band { dist - taper } else { 9999 };
        let pa = pseudo_angle(p, q);
        // the middle of the iris to its edge
        let s = ((rr - 220) * 1000 / 780).clamp(0, 1000);
        // the fibres curl a little as they run out
        let pa = pa + s / 4;
        let base = if s < 330 {
            mix(mix(c.iris, c.sclera, 520), c.iris, s * 1000 / 330)
        } else if s < 850 {
            mix(c.iris, c.ring, (s - 330) * 1000 / 520)
        } else {
            mix(c.ring, scale(c.ring, 220), (s - 850) * 1000 / 150)
        };
        // long fibres that run out from the pupil and flicker like flames
        let coarse = vnoise(3, pa * 1000 / 34);
        let fine = vnoise(4, pa * 1000 / 9);
        let flame = vnoise(5, pa * 1000 / 70 + frame * 1000 / 1300);
        let fine2 = vnoise(6, pa * 1000 / 5);
        let crypt = vnoise(7, pa * 1000 / 26 + s * 6);
        let fibre = (340 + coarse * 3 / 10 + fine * 2 / 10 + fine2 * 2 / 10 + flame * 3 / 10).clamp(0, 1000);
        // a bright collar round the pupil and a ring a third of the way out
        let hot = (1000 - s * 2).max(0);
        let collar = (1000 - (s - 360).abs() * 9).max(0) * 160 / 1000;
        let growth = (tri(s * 7, 1000) - 500) * 90 / 500;
        let halo = if s < 90 { (90 - s) * 3 } else { 0 };
        let mut b = fibre * (1000 - s * 430 / 1000) / 1000 + hot * 280 / 1000 + collar + g.flare * 280 / 1000 + growth - halo;
        // dark pits in the fibres, like the real thing
        if crypt > 770 && s > 230 && s < 800 {
            b = b * 580 / 1000;
        }
        // the rim of the V glows
        let glow = if rim <= 330 && rim > 0 { (1000 - rim * 3) * 7 / 10 } else { 0 };
        let mut colour = base;
        if glow > 0 {
            colour = mix(base, mix(c.sclera, c.vein, 300), glow);
            b = b.max(700 + glow / 3);
        }
        // the limbal ring is dark
        if s > 900 {
            b = b * (1000 - (s - 900) * 5) / 1000;
        }
        // a flare turns the iris white-hot
        colour = mix(colour, c.sclera, g.flare * 4 / 10);
        (b * (650 + shade * 350 / 1000) / 1000, colour)
    }

    /// The white of the eye (a glossy dark ball lit from the front): brightness and colour.
    #[allow(clippy::too_many_arguments)]
    fn white(&self, g: &Geometry, c: &EyeColors, col: i64, row: i64, shade: i64, rr: i64, u2: i64, v2: i64, frame: i64) -> (i64, u32) {
        let lit = shade * shade / 1000;
        let mut colour = mix(c.ring, c.sclera, 220 + lit * 6 / 10);
        let mut b = 380 + lit * 560 / 1000 + (vnoise(8, col * 700 + row * 410) - 500) / 7;
        // a soft glow next to the iris
        if rr < 1300 {
            colour = mix(colour, c.iris, (1300 - rr) * 700 / 300);
            b += (1300 - rr) / 4;
        }
        // veins running in from the corners
        let along = (u2.abs() * 1000 / g.wa_r.max(1)).min(1000);
        let vein = vnoise(13, (v2 * 1000 / 900) * 3 + u2.signum() * 999 + frame / 90) > 760 && along > 250;
        if vein {
            colour = mix(c.vein, c.ring, 300);
            b = b.max(420 + along / 4);
        }
        // the inner corner is a small pink-hot lump
        let inner = (-u2).max(0) * 1000 / g.wa_l.max(1);
        if inner > 760 {
            let k = ((inner - 760) * 1000 / 240).min(1000);
            colour = mix(colour, mix(c.vein, c.sclera, 260), k * 7 / 10);
            b = b.max(500 + k / 3);
        }
        // the ends of the eye are armoured with small scales
        if along > 640 {
            let k = (along - 640) * 1000 / 360;
            let pat = ((col + (row & 1)) & 1) as i64;
            b = b * (1000 - k * (350 - pat * 200) / 1000) / 1000;
            colour = mix(colour, c.ring, k / 2);
        }
        (b, colour)
    }

    /// What is outside the lids: the brow of scales with its spikes, the lower lid, the glow.
    /// `m` is `[u2, v2, wa, x2, curve, up, down, dither]` of the cell.
    fn surround(&self, g: &Geometry, c: &EyeColors, col: i64, row: i64, m: [i64; 8], frame: i64) -> Cell {
        let [u2, v2, wa, x2, curve, up, down, dither] = m;
        // how far above the upper lid or below the lower one, in the slanted frame
        let above = if v2 < 0 { Some(-up - v2) } else { None };
        let below = if v2 >= 0 { Some(v2 - down) } else { None };
        let tip = if x2 > 1000 { (u2.abs() - wa).max(0) } else { 0 };
        let squint = g.squint;
        // the brow: thick over the middle, with a ridge of scales
        let ridge = g.ha * (190 + 120 * squint / 1000) / 1000 * curve.clamp(260, 1000) / 1000;
        if let Some(h) = above.filter(|&h| x2 <= 1320 && h >= 0 && h <= ridge) {
            let k = h * 1000 / ridge.max(1);
            let lit = (wa - u2).clamp(0, 2 * wa) * 180 / (2 * wa).max(1);
            let crease = if (col * 2 + row * 3) % 9 == 0 { 220 } else { 0 };
            let scale_b = 470 + lit - crease + (hash((col / 2) as u32, row as u32, 5) % 300) as i64;
            let ch = if (col + row) & 1 == 0 { b'/' } else { b'\\' };
            let fade = 1000 - k * 6 / 10;
            // the top edge of the brow shines
            let (ch, b) = if k > 880 { (b'_', 720) } else { (ch, scale_b * fade / 1000) };
            let colour = mix(mix(c.vein, c.ring, 450), scale(c.ring, 330), k);
            return Cell { ch, fg: scale(colour, 260 + b * 740 / 1000) };
        }
        // spikes on the brow, taller when it glares
        if let Some(h) = above.filter(|&h| h > ridge * 6 / 10 && x2 <= 1500) {
            let rise = g.ha * (380 + 420 * squint / 1000) / 1000;
            for (k, (pos, size)) in [(-300i64, 600i64), (250, 1000), (650, 760)].into_iter().enumerate() {
                let centre = pos * wa / 1000;
                let t = (h - ridge * 6 / 10) * 1000 / (rise * size / 1000).max(1);
                let half = (wa * 85 / 1000) * (1000 - t.min(1000)) / 1000;
                if t < 1000 && (u2 - centre).abs() <= half {
                    let ch = if t > 800 {
                        b'^'
                    } else if u2 < centre {
                        b'/'
                    } else {
                        b'\\'
                    };
                    let b = 780 - t * 4 / 10 + k as i64 * 20;
                    return Cell { ch, fg: scale(mix(c.vein, c.sclera, 150 + (1000 - t) / 6), 300 + b * 700 / 1000) };
                }
            }
        }
        // the lower lid: a thin ridge of scales
        let low = g.ha * 150 / 1000 * curve.max(240) / 1000;
        if let Some(h) = below.filter(|&h| x2 <= 1200 && h >= 0 && h <= low) {
            let k = h * 1000 / low.max(1);
            let ch = if (col + row) & 1 == 0 { b'\\' } else { b'/' };
            return Cell { ch, fg: scale(mix(c.ring, c.vein, 300), 520 - k * 3 / 10) };
        }
        // the glow in the air, which breathes
        let d = above.or(below).unwrap_or(0).max(0) + tip * 6 / 10;
        let reach = g.ha * 900 / 1000;
        let glow = (1000 - d * 1000 / reach.max(1)).max(0);
        let glow = glow * glow / 1000 * (780 + tri(frame, 4200) * 220 / 1000 + g.flare / 6) / 1000;
        if glow > 25 && glow * 3 / 2 > dither {
            let ch = RAMP[(1 + glow * 5 / 1000).clamp(1, 6) as usize];
            return Cell { ch, fg: scale(mix(c.ring, c.vein, 400), 120 + glow * 480 / 1000) };
        }
        // asleep: z's float up from the corner
        if g.sleep > 500 {
            let t = frame / 90;
            let (u, v) = (col * 1000 + 500 - g.cx, row * 2000 + 1000 - g.cy);
            for k in 0..3i64 {
                let age = (t + k * 14) % 42;
                let zu = g.wa_r * 3 / 4 + age * 330 + (age * age % 7) * 120;
                let zv = -g.ha / 3 - age * 520;
                if (u - zu).abs() < 500 && (v - zv).abs() < 1000 {
                    let ch = if age < 14 { b'z' } else { b'Z' };
                    return Cell { ch, fg: scale(mix(c.ring, c.sclera, 300 + k * 150), 1000 - age * 18) };
                }
            }
        }
        Cell::default()
    }
}

struct Geometry {
    cx: i64,
    cy: i64,
    rb: i64,
    wa_l: i64,
    wa_r: i64,
    ha: i64,
    ri: i64,
    icx: i64,
    icy: i64,
    gx_abs: i64,
    pupil: i64,
    lid: i64,
    squint: i64,
    flare: i64,
    sleep: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: EyeColors = EyeColors { sclera: 0xE9E3FF, vein: 0x9A6BFF, iris: 0xB794FF, ring: 0x5B2BC0, pupil: 0x08060F };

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
    fn the_pupil_is_a_v() {
        let mut e = Eye::new(7);
        e.resize(128, 46);
        run(&mut e, 0, 2500, None);
        let rows: Vec<Vec<usize>> = (0..46).map(|r| (0..128).filter(|&c| e.cell(c, r).fg == C.pupil).collect()).collect();
        let first = rows.iter().position(|r| !r.is_empty()).expect("a pupil");
        let last = rows.iter().rposition(|r| !r.is_empty()).unwrap();
        assert!(last > first + 3, "a pupil several rows tall");
        let (top, bottom) = (&rows[first], &rows[last]);
        let spread = |r: &Vec<usize>| r.last().unwrap() - r[0];
        assert!(spread(top) > spread(bottom), "wide at the top, narrow at the bottom");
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
    fn every_click_does_something_and_then_calms() {
        for seed in 1..40u32 {
            let mut e = Eye::new(seed);
            e.resize(128, 46);
            let t = run(&mut e, 0, 600, None);
            let calm = picture(&e);
            e.click(t, 30_000, 20_000);
            assert!(e.busy() || e.snap_until > t, "seed {seed}: something started");
            let t = run(&mut e, t, t + 250, None);
            let during = picture(&e);
            assert!(calm.iter().zip(&during).filter(|(a, b)| a != b).count() > 30, "seed {seed}: the picture changed");
            run(&mut e, t, t + 5000, None);
            assert!(!e.busy(), "seed {seed}: calm again");
        }
    }

    #[test]
    fn clicks_vary() {
        let mut e = Eye::new(5);
        e.resize(128, 46);
        let mut seen = [false; CLICK_KINDS as usize];
        let mut last = u32::MAX;
        for i in 0..40u64 {
            e.click(i * 10_000, 60_000, 30_000);
            assert!(e.last_click != last, "never the same twice in a row");
            last = e.last_click;
            seen[e.last_click as usize] = true;
        }
        assert!(seen.iter().all(|&s| s), "{seen:?}");
    }

    #[test]
    fn works_at_any_size() {
        for (c, r) in [(0, 0), (1, 1), (20, 6), (300, 120), (3, 100)] {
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
        let open = picture(&e).iter().filter(|c| c.ch > b' ').count();
        let t = run(&mut e, 40, SLEEP_AFTER_MS + 9000, None);
        assert!(e.asleep(), "{}", e.sleep);
        let shut = picture(&e).iter().filter(|c| c.ch > b' ').count();
        assert!(shut < open, "a shut eye draws less: {shut} against {open}");
        e.wake(t);
        run(&mut e, t, t + 3000, None);
        assert!(!e.asleep() && e.sleep == 0, "{}", e.sleep);
    }

    #[test]
    fn colours_mix() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0), 0);
        assert_eq!(mix(0x000000, 0xFFFFFF, 1000), 0xFFFFFF);
        assert_eq!(mix(0x102030, 0x102030, 500), 0x102030);
        assert!(smooth(500) == 500 && smooth(0) == 0 && smooth(1000) == 1000);
        assert!((sin_milli(1571) - 1000).abs() < 30 && cos_milli(0) > 950 && sin_milli(4712) < -950);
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

    #[test]
    fn dump() {
        let mut e = Eye::new(7);
        e.resize(140, 48);
        let mut t = 0;
        while t < 3000 {
            t += FRAME_MS;
            e.advance(t, Some((600, -250)));
            e.render(&C, t, &mut |_, _, _| {});
        }
        for r in 0..48 {
            let s: String = (0..140)
                .map(|c| {
                    let ch = e.cell(c, r).ch;
                    if ch == 0 {
                        ' '
                    } else {
                        ch as char
                    }
                })
                .collect();
            std::println!("{s}");
        }
    }
}
