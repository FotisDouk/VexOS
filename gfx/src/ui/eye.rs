//! The eye: an animated wallpaper made of text characters (`theme wallpaper eye`).
//!
//! A 3D eyeball, drawn as ASCII art on a grid of text cells: a shaded white of the eye with
//! veins, an iris of fibres, a pupil in the shape of a V (VexOS's letter), lids that blink, a
//! highlight, and glitches that run through the picture. The iris follows a point (the mouse)
//! slowly and smoothly; a click makes the pupil flinch and the picture glitch.
//!
//! [`Eye`] holds the state and makes the cells; the desktop draws them with the 8x16 font in
//! the colours of [`EyeColors`] (the theme's `eye.*` settings). Only integers are used (lengths
//! in thousandths of a cell, so a cell is 1000 wide and 2000 tall), and nothing panics.

use alloc::vec::Vec;

/// The colours of the eye as `0x00RRGGBB`; the theme's `eye.sclera`, `eye.vein`, `eye.iris`,
/// `eye.ring` and `eye.pupil`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EyeColors {
    /// The white of the eye.
    pub sclera: u32,
    /// The veins, and the glitches.
    pub vein: u32,
    /// The middle of the iris.
    pub iris: u32,
    /// The outer edge of the iris, and the lids.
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
const RAMP: &[u8; 10] = b" .:-=+*#%@";
/// Milliseconds between two pictures (25 a second).
pub const FRAME_MS: u64 = 40;
/// The time the gaze takes to follow (the larger, the slower).
const FOLLOW_MS: i64 = 650;
/// How long a click's pupil flinch and glitch last.
const FLINCH_MS: i64 = 900;
const GLITCH_MS: i64 = 600;
/// Left alone this long (no pointer movement, no click) it falls asleep.
pub const SLEEP_AFTER_MS: u64 = 60_000;

pub struct Eye {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    /// Where the eye looks, -1000 to 1000 on each axis (thousandths of the way to the edge).
    gaze: (i64, i64),
    /// 0 (shut) to 1000 (open).
    lid: i64,
    /// Flinch and glitch strength, 1000 just after a click.
    flinch: i64,
    glitch: i64,
    seed: u32,
    last_ms: u64,
    next_blink: u64,
    blink_from: u64,
    next_glitch: u64,
    glitch_seed: u32,
    /// When the pointer or a click last woke it, and how deep asleep it is (0 awake, 1000 fast
    /// asleep).
    awake_at: u64,
    sleep: i64,
}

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
/// order, which is all the fibres and veins need).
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

impl Eye {
    pub fn new(seed: u32) -> Eye {
        Eye {
            cols: 0,
            rows: 0,
            cells: Vec::new(),
            gaze: (0, 0),
            lid: 1000,
            flinch: 0,
            glitch: 0,
            seed: seed | 1,
            last_ms: 0,
            next_blink: 2500,
            blink_from: u64::MAX,
            next_glitch: 4000,
            glitch_seed: 1,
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
        self.cols = 0;
        self.rows = 0;
        if n == 0 || n > 1 << 20 || self.cells.try_reserve_exact(n).is_err() {
            return n == 0;
        }
        self.cells.resize(n, Cell::default());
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

    /// A click: the pupil flinches and the picture glitches.
    pub fn click(&mut self) {
        self.flinch = 1000;
        self.glitch = 1000;
        self.glitch_seed = self.rand();
        self.lid = 1000;
        self.sleep = 0;
        self.blink_from = u64::MAX;
    }

    /// Moves everything on to `now_ms`. `look`: where the pointer is, as thousandths of the way
    /// from the eye to the screen's edge on each axis (clamped), or `None` to look ahead.
    pub fn advance(&mut self, now_ms: u64, look: Option<(i64, i64)>) {
        let dt = now_ms.saturating_sub(self.last_ms).min(250) as i64;
        self.last_ms = now_ms;
        let (tx, ty) = look.map_or((0, 0), |(x, y)| (x.clamp(-1000, 1000), y.clamp(-1000, 1000)));
        // exponential approach: slow and smooth, never a jump
        let k = (dt * 1000 / FOLLOW_MS).clamp(0, 1000);
        self.gaze.0 += (tx - self.gaze.0) * k / 1000;
        self.gaze.1 += (ty - self.gaze.1) * k / 1000;
        // alone for a while: the lids sink slowly (over about 4 s); a pointer wakes it quickly
        if now_ms.saturating_sub(self.awake_at) > SLEEP_AFTER_MS {
            self.sleep = (self.sleep + dt * 1000 / 4000).min(1000);
        } else {
            self.sleep = (self.sleep - dt * 1000 / 500).max(0);
        }
        self.flinch = (self.flinch - dt * 1000 / FLINCH_MS).max(0);
        self.glitch = (self.glitch - dt * 1000 / GLITCH_MS).max(0);
        // blinking: shut in 90 ms, open in 160 ms, every 3 to 8 seconds
        if self.sleep > 0 {
            // no blinking in bed
            self.next_blink = now_ms + 3000;
        }
        if now_ms >= self.next_blink && self.blink_from == u64::MAX {
            self.blink_from = now_ms;
        }
        if self.blink_from != u64::MAX {
            let t = now_ms.saturating_sub(self.blink_from) as i64;
            self.lid = if t < 90 {
                1000 - t * 1000 / 90
            } else if t < 250 {
                (t - 90) * 1000 / 160
            } else {
                self.blink_from = u64::MAX;
                self.next_blink = now_ms + 3000 + (self.rand() % 5000) as u64;
                1000
            };
        }
        // now and then a small glitch of its own
        if now_ms >= self.next_glitch {
            self.glitch = self.glitch.max(150);
            self.glitch_seed = self.rand();
            self.next_glitch = now_ms + 5000 + (self.rand() % 9000) as u64;
        }
    }

    /// Makes the picture for the state; calls `changed(col, row, len)` for each run of cells
    /// (on one row) that differ from the picture before.
    pub fn render(&mut self, c: &EyeColors, now_ms: u64, changed: &mut dyn FnMut(usize, usize, usize)) {
        let (cols, rows) = (self.cols, self.rows);
        if cols == 0 || rows == 0 {
            return;
        }
        let g = self.geometry();
        let glitch = self.glitch;
        let gseed = self.glitch_seed;
        let frame = (now_ms / FRAME_MS) as u32;
        for row in 0..rows {
            // a glitching picture tears: whole rows slide sideways
            let shift = if glitch > 0 && (hash(row as u32, gseed, 7) % 1000) < (glitch / 5) as u32 {
                (hash(row as u32, gseed, 9) % 9) as i64 - 4
            } else {
                0
            };
            let mut run_start = usize::MAX;
            for col in 0..cols {
                let mut cell = self.pixel(&g, c, col as i64 - shift, row as i64, frame);
                let (du, dv) = ((col as i64 * 1000 + 500 - g.cx).abs(), (row as i64 * 2000 + 1000 - g.cy).abs());
                let near = glitch > 500 || (du < g.wa * 14 / 10 && dv < g.ha * 15 / 10);
                if glitch > 0 && near && (hash(col as u32, row as u32, gseed ^ frame) % 1000) < (glitch / 7) as u32 {
                    const NOISE: &[u8; 10] = b"01#%&@$/\\|";
                    let h = hash(col as u32, row as u32, frame);
                    cell.ch = NOISE[(h % 10) as usize];
                    cell.fg = if h & 0x100 != 0 { c.vein } else { mix(c.sclera, c.iris, 400) };
                }
                let at = row * cols + col;
                let differs = self.cells.get(at).is_some_and(|old| *old != cell);
                if differs {
                    if let Some(slot) = self.cells.get_mut(at) {
                        *slot = cell;
                    }
                    if run_start == usize::MAX {
                        run_start = col;
                    }
                } else if run_start != usize::MAX {
                    changed(run_start, row, col - run_start);
                    run_start = usize::MAX;
                }
            }
            if run_start != usize::MAX {
                changed(run_start, row, cols - run_start);
            }
        }
    }

    fn geometry(&self) -> Geometry {
        let (cols, rows) = (self.cols as i64, self.rows as i64);
        // a cell is 1000 wide and 2000 tall, so the half height is rows * 1000
        let rb = (cols * 330).min(rows * 880).max(1000);
        let wa = rb * 118 / 100;
        let ha = rb * 78 / 100;
        let ps = 470 + ((self.last_ms / 24 % 120) as i64 - 60).abs() - 30;
        let pupil = ps * (1000 - 580 * self.flinch / 1000) / 1000;
        let (gx, gy) = self.gaze;
        let reach = gx.abs().max(gy.abs());
        let ri = rb * 500 / 1000 * (1000 - 260 * reach / 1000) / 1000;
        Geometry {
            cx: cols * 500,
            cy: rows * 1000,
            rb,
            wa,
            ha,
            ri: ri.max(1),
            icx: gx * rb * 600 / 1_000_000,
            icy: gy * rb * 220 / 1_000_000,
            pupil,
            sleep: self.sleep,
            lid: self.lid * (1000 - self.sleep * 960 / 1000) / 1000,
        }
    }

    /// The cell at (`col`, `row`), which may lie off the grid (a torn row).
    fn pixel(&self, g: &Geometry, c: &EyeColors, col: i64, row: i64, frame: u32) -> Cell {
        let u = col * 1000 + 500 - g.cx;
        let v = row * 2000 + 1000 - g.cy;
        let off = Cell::default();
        // the almond between the lids
        let x2 = (u * u * 1000 / (g.wa * g.wa)).min(1000);
        let curve = 1000 - x2;
        let up = g.ha * g.lid / 1000 * curve / 1000;
        let down = g.ha * (400 + 600 * g.lid / 1000) / 1000 * 62 / 100 * curve / 1000;
        let inside = u.abs() <= g.wa && v >= -up && v <= down;
        let edge = if inside { (v + up).min(down - v) } else { (-up - v).max(v - down) };
        if !inside {
            // beyond the lid: a dark lash line, then a faint speckle
            if u.abs() <= g.wa + 1500 && -edge <= 2200 && -edge >= 0 {
                let h = hash(col as u32, row as u32, 3);
                if -edge < 1500 {
                    return Cell { ch: if v < 0 { b'=' } else { b'-' }, fg: scale(c.ring, 760 - -edge * 200 / 1500) };
                }
                if h % 3 == 0 {
                    return Cell { ch: b'.', fg: scale(c.ring, 260) };
                }
            } else if g.sleep > 500 && col >= 0 {
                // sleeping: Z letters drift up and to the right from the corner of the eye
                let t = (frame / 3) as i64;
                for k in 0..3i64 {
                    let age = (t + k * 14) % 42;
                    let zu = g.wa * 3 / 4 + age * 330 + (age * age % 7) * 120;
                    let zv = -g.ha / 3 - age * 520;
                    if (u - zu).abs() < 500 && (v - zv).abs() < 1000 {
                        let ch = if age < 14 { b'z' } else { b'Z' };
                        return Cell { ch, fg: scale(mix(c.ring, c.sclera, 300 + k * 150), 1000 - age * 18) };
                    }
                }
                if hash(col as u32, row as u32, frame / 6) % 211 == 0 {
                    return Cell { ch: b'.', fg: scale(c.vein, 200) };
                }
            } else if hash(col as u32, row as u32, frame / 6) % 211 == 0 {
                return Cell { ch: b'.', fg: scale(c.vein, 200) };
            }
            return off;
        }
        if edge < 1100 {
            // the rim of the lid
            return Cell { ch: if v < 0 { b'#' } else { b'=' }, fg: scale(mix(c.ring, c.sclera, 220), 900) };
        }
        // the ball: how much it faces us
        let r2 = u * u + v * v;
        let z = isqrt((g.rb * g.rb - r2).max(0));
        let shade = z * 1000 / g.rb;
        // where this cell is on the iris
        let (p, q) = (u - g.icx, v - g.icy);
        let ir2 = (p * p + q * q) * 1_000_000 / (g.ri * g.ri);
        let rr = isqrt(ir2);
        let pa = pseudo_angle(p, q);
        if rr <= 1000 {
            return self.iris(g, c, p * 1000 / g.ri, q * 1000 / g.ri, rr, pa, shade);
        }
        // the white of the eye, darker towards its rim, with veins running outwards
        let vein_zone = rr > 1250 && rr < 3400;
        if vein_zone && hash((pa / 47) as u32, 5, self.seed_for_veins()) % 5 == 0 && hash(col as u32, row as u32, 11) % 5 != 0 {
            let ch = [b'-', b'\\', b'|', b'/', b'-', b'\\', b'|', b'/'][(pa / 500).clamp(0, 7) as usize];
            return Cell { ch, fg: scale(c.vein, 500 + shade * 450 / 1000) };
        }
        let level = 3 + (shade * 3 / 1000).clamp(0, 3);
        let noise = hash(col as u32, row as u32, 17) % 4;
        let idx = if noise == 0 { level - 1 } else { level }.clamp(1, 9) as usize;
        // a faint ring of shadow just round the iris
        let dim = if rr < 1180 { 500 + (rr - 1000) * 2 } else { 1000 };
        Cell { ch: RAMP[idx], fg: scale(c.sclera, (520 + shade * 480 / 1000) * dim / 1000) }
    }

    fn seed_for_veins(&self) -> u32 {
        0x51ED
    }

    #[allow(clippy::too_many_arguments)]
    fn iris(&self, g: &Geometry, c: &EyeColors, p: i64, q: i64, rr: i64, pa: i64, shade: i64) -> Cell {
        // the V: two arms meeting at the bottom
        let ps = g.pupil;
        let dist = ((p.abs()) - (ps - q) / 2).abs();
        if q >= -ps - 40 && q <= ps + 60 {
            if dist <= 170 {
                return Cell { ch: if (p + q) & 1 == 0 { b' ' } else { b'.' }, fg: c.pupil };
            }
            if dist <= 380 {
                return Cell { ch: if dist <= 300 { b'*' } else { b'+' }, fg: mix(c.iris, c.sclera, 450) };
            }
        }
        // a bright highlight, upper left
        let (hp, hq) = (p + 380, q + 440);
        if hp * hp + hq * hq < 90_000 {
            return Cell { ch: b'@', fg: mix(c.sclera, 0xFFFFFF, 500) };
        }
        // fibres running out from the middle, brighter near the pupil
        let fibre = 620 + (hash((pa / 31) as u32, 1, 2) % 380) as i64;
        let radial = 1000 - rr * 600 / 1000;
        let level = (fibre * radial / 1000).clamp(0, 999);
        let mut idx = (4 + level * 5 / 1000) as usize;
        if rr > 880 {
            idx = idx.max(7);
        }
        let base = mix(c.iris, c.ring, rr);
        let dark = if rr > 880 { 500 } else { 1000 };
        Cell { ch: RAMP[idx.min(9)], fg: scale(base, (760 + shade * 240 / 1000) * dark / 1000) }
    }
}

struct Geometry {
    cx: i64,
    cy: i64,
    rb: i64,
    wa: i64,
    ha: i64,
    ri: i64,
    icx: i64,
    icy: i64,
    pupil: i64,
    lid: i64,
    sleep: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: EyeColors = EyeColors { sclera: 0xE9E3FF, vein: 0x6B3FD4, iris: 0xB794FF, ring: 0x5B2BC0, pupil: 0x0B0B10 };

    fn picture(e: &Eye) -> Vec<Cell> {
        (0..e.rows()).flat_map(|r| (0..e.cols()).map(move |c| (c, r))).map(|(c, r)| e.cell(c, r)).collect()
    }

    fn draw(e: &mut Eye, now: u64, look: Option<(i64, i64)>) -> usize {
        e.advance(now, look);
        let mut n = 0;
        e.render(&C, now, &mut |_, _, len| n += len);
        n
    }

    #[test]
    fn draws_something_and_reports_changes() {
        let mut e = Eye::new(7);
        assert!(e.resize(128, 46));
        let n = draw(&mut e, 40, None);
        assert!(n > 1000, "the first picture is mostly new: {n}");
        let shown = picture(&e).iter().filter(|c| c.ch != 0 && c.ch != b' ').count();
        assert!(shown > 1000, "{shown} cells drawn");
        // the same state again changes (almost) nothing
        let again = draw(&mut e, 40, None);
        assert!(again < 200, "{again}");
    }

    #[test]
    fn the_pupil_is_a_v() {
        let mut e = Eye::new(7);
        e.resize(128, 46);
        draw(&mut e, 40, None);
        // the pupil's colour is in the middle, as two arms that meet below
        let rows: Vec<Vec<usize>> = (0..46).map(|r| (0..128).filter(|&c| e.cell(c, r).fg == C.pupil).collect()).collect();
        let first = rows.iter().position(|r| !r.is_empty()).expect("a pupil");
        let last = rows.iter().rposition(|r| !r.is_empty()).unwrap();
        let (top, bottom) = (&rows[first], &rows[last]);
        assert!(top.len() >= 2 && top.last().unwrap() - top[0] > bottom.last().unwrap() - bottom[0], "wide at the top, narrow at the bottom");
    }

    #[test]
    fn the_gaze_follows_slowly() {
        let mut e = Eye::new(1);
        e.resize(100, 40);
        e.advance(40, Some((1000, 0)));
        let first = e.gaze.0;
        assert!(first > 0 && first < 200, "one frame moves a little: {first}");
        for t in 2..=30u64 {
            e.advance(t * 40, Some((1000, 0)));
        }
        assert!(e.gaze.0 > 800, "and after a second or so it is there: {}", e.gaze.0);
        // a long pause between frames does not jump either
        let mut f = Eye::new(1);
        f.advance(10_000, Some((1000, 0)));
        assert!(f.gaze.0 < 400, "{}", f.gaze.0);
    }

    #[test]
    fn a_click_flinches_and_glitches_then_calms() {
        let mut e = Eye::new(3);
        e.resize(128, 46);
        draw(&mut e, 40, None);
        let calm = picture(&e);
        e.click();
        draw(&mut e, 80, None);
        let hit = picture(&e);
        let different = calm.iter().zip(&hit).filter(|(a, b)| a != b).count();
        assert!(different > 100, "{different}");
        for t in 3..60u64 {
            draw(&mut e, t * 40, None);
        }
        assert_eq!((e.flinch, e.glitch), (0, 0));
    }

    #[test]
    fn works_at_any_size() {
        for (c, r) in [(0, 0), (1, 1), (20, 6), (300, 120), (3, 100)] {
            let mut e = Eye::new(9);
            assert!(e.resize(c, r));
            draw(&mut e, 40, Some((500, -500)));
            e.click();
            draw(&mut e, 80, Some((-1000, 1000)));
            assert_eq!(e.cell(c + 5, r + 5), Cell::default());
        }
    }

    #[test]
    fn falls_asleep_when_left_alone_and_wakes_on_a_pointer() {
        let mut e = Eye::new(5);
        e.resize(128, 46);
        let open = { draw(&mut e, 40, None); picture(&e).iter().filter(|c| c.ch > b' ').count() };
        let mut t = 40u64;
        while t < SLEEP_AFTER_MS + 8000 {
            t += 40;
            draw(&mut e, t, None);
        }
        assert!(e.asleep(), "{}", e.sleep);
        let shut = picture(&e).iter().filter(|c| c.ch > b' ').count();
        assert!(shut < open * 2 / 3, "a shut eye draws much less: {shut} against {open}");
        e.wake(t);
        for _ in 0..40 {
            t += 40;
            draw(&mut e, t, None);
        }
        assert!(!e.asleep() && e.sleep == 0, "{}", e.sleep);
    }

    #[test]
    fn colours_mix() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0), 0);
        assert_eq!(mix(0x000000, 0xFFFFFF, 1000), 0xFFFFFF);
        assert_eq!(mix(0x102030, 0x102030, 500), 0x102030);
    }
}
