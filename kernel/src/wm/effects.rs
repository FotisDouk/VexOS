//! 3D desktop effects (M7): the cube that turns when the desktop changes, and windows that scale
//! and fade as they open and close or fly to and from their taskbar button.
//!
//! An effect is made of two pictures of one rectangle of the screen, `a` (how it looked before
//! the change) and `b` (after), and plays a short film between them into `out`. The manager
//! takes `a` from the back buffer before it composes the change, composes it without drawing
//! it, takes `b`, then each step asks for the frame at the time and puts it on the screen
//! (`Compositor::present_region`). When the film ends, or a key or click comes, the region is
//! simply composed again for real, so the real picture is always what stays.
//!
//! Everything is drawn with integers (`gfx::g3d` for the cube). Nothing here allocates except
//! `Effect::new`, which checks the heap with `picture::fits` and returns `None` rather than
//! panic: then the change is instant.

use crate::{heap, picture};
use alloc::vec::Vec;
use gfx::fixed::{Vec3, ONE};
use gfx::g3d::{Camera, Light, Mesh, Renderer, Texture, Transform, Vertex};
use gfx::{blend, Canvas, Rect, View};

/// How long each film takes, in ms (the spec's times).
pub const CUBE_MS: u64 = 350;
pub const WINDOW_MS: u64 = 150;
pub const FLY_MS: u64 = 250;
pub const VIEW_MS: u64 = 150;
/// A film frame that takes longer than this ends the film (the spec's 100 ms).
pub const SLOW_MS: u64 = 100;
/// The most pixels a region may have for a film (more is too slow to be worth it).
pub const MAX_PIXELS: usize = 3_200_000;
/// A window opens by growing from this many percent of its size.
pub const POP_PERCENT: i32 = 85;

/// What `theme effects` says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// The cube and the window films.
    All,
    /// Window films only: desktops switch at once.
    Windows,
    /// Nothing is animated.
    Off,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::All => "all",
            Level::Windows => "windows",
            Level::Off => "off",
        }
    }

    pub fn from_name(s: &str) -> Option<Level> {
        match s.to_ascii_lowercase().as_str() {
            "all" | "on" => Some(Level::All),
            "windows" => Some(Level::Windows),
            "off" | "none" => Some(Level::Off),
            _ => None,
        }
    }

    pub fn cube(self) -> bool {
        self == Level::All
    }

    pub fn windows(self) -> bool {
        self != Level::Off
    }

    /// What the tray's icon switches to: everything on becomes off, anything else all.
    pub fn toggled(self) -> Level {
        if self == Level::All {
            Level::Off
        } else {
            Level::All
        }
    }
}

/// What the film shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The region turns as a cube: the new picture comes from the right (`dir` +1, a higher
    /// desktop) or from the left (-1).
    Cube { dir: i32 },
    /// A picture of `win` (a rectangle of the region) grows out of `to` and fades in (`appear`),
    /// or shrinks into `to` and fades out. The rest of the region is the other picture.
    Sprite { win: Rect, to: Rect, appear: bool },
}

pub struct Effect {
    pub kind: Kind,
    pub region: Rect,
    start: u64,
    ms: u64,
    a: Vec<u32>,
    b: Vec<u32>,
    out: Vec<u32>,
    renderer: Renderer,
}

/// A copy of the `r` part of a picture `pitch` pixels wide, or `None` if the heap cannot hold it.
pub fn snapshot(back: &[u32], pitch: usize, r: Rect) -> Option<Vec<u32>> {
    if r.w <= 0 || r.h <= 0 {
        return None;
    }
    let (w, h) = (r.w as usize, r.h as usize);
    let mut v = heap::try_with_capacity::<u32>(w.checked_mul(h)?)?;
    for y in 0..h {
        let from = (r.y as usize + y) * pitch + r.x as usize;
        v.extend_from_slice(back.get(from..from + w)?);
    }
    Some(v)
}

impl Effect {
    /// Memory a film over `r` needs, in bytes, for `kind`.
    pub fn memory(kind: Kind, r: Rect) -> usize {
        let px = r.w.max(0) as usize * r.h.max(0) as usize;
        let buffers = if matches!(kind, Kind::Cube { .. }) { 4 } else { 3 };
        px.saturating_mul(4 * buffers)
    }

    /// Whether a film of `kind` over `r` is worth trying and fits.
    pub fn possible(kind: Kind, r: Rect) -> bool {
        let px = r.w.max(0) as usize * r.h.max(0) as usize;
        px > 0 && px <= MAX_PIXELS && picture::fits(Self::memory(kind, r))
    }

    /// A film from `a` to `b` (both `region` in size), starting at `now` and taking `ms` (ms).
    pub fn new(kind: Kind, region: Rect, a: Vec<u32>, b: Vec<u32>, now: u64, ms: u64) -> Option<Effect> {
        let n = region.w.max(0) as usize * region.h.max(0) as usize;
        if n == 0 || a.len() != n || b.len() != n {
            return None;
        }
        let mut out = heap::try_with_capacity::<u32>(n)?;
        out.extend_from_slice(&a);
        Some(Effect { kind, region, start: now, ms, a, b, out, renderer: Renderer::new() })
    }

    /// How far along it is at `now`, 0 to `ONE`.
    pub fn progress(&self, now: u64) -> i32 {
        progress(self.start, self.ms, now)
    }

    pub fn done(&self, now: u64) -> bool {
        now >= self.start.saturating_add(self.ms)
    }

    /// The frame at `now` (see `pixels`).
    pub fn frame(&mut self, now: u64) {
        let t = ease(self.progress(now));
        let (w, h) = (self.region.w as usize, self.region.h as usize);
        match self.kind {
            Kind::Cube { dir } => self.cube(t, dir, w, h),
            Kind::Sprite { win, to, appear } => {
                let (base, src) = if appear { (&self.a, &self.b) } else { (&self.b, &self.a) };
                self.out.copy_from_slice(base);
                // (the rectangles are in screen pixels: the picture's are the region's)
                let rel = |r: Rect| Rect::new(r.x - self.region.x, r.y - self.region.y, r.w, r.h);
                let (win, to) = (rel(win), rel(to));
                let (from, goal, alpha) = if appear { (to, win, t) } else { (win, to, ONE - t) };
                let dst = lerp_rect(from, goal, t);
                draw_sprite(&mut self.out, w, h, src, win, dst, (alpha * 255 / ONE).clamp(0, 255) as u8);
            }
        }
    }

    /// The picture of the last `frame` (the region's size).
    pub fn pixels(&self) -> &[u32] {
        &self.out
    }

    fn cube(&mut self, t: i32, dir: i32, w: usize, h: usize) {
        self.out.fill(0);
        // The front face (z = +W) is the picture of the region itself, so at the start it
        // fills the screen exactly: the camera sits where a 60 degree view is as tall as it.
        let half_h = ONE;
        let half_w = ((half_h as i64 * w as i64) / h as i64).clamp(ONE as i64 / 4, 16 * ONE as i64) as i32;
        let z0 = ((half_h as i64 * 113_512) >> 16) as i32;
        self.renderer.set_camera(Camera {
            pos: Vec3::new(0, 0, z0 + half_w),
            target: Vec3::ZERO,
            fov: ONE / 6,
            near: ONE / 10,
            far: 100 * ONE,
        });
        self.renderer.set_light(Light { dir: Vec3::new(0, 0, ONE), ambient: ONE, diffuse: 0 });
        self.renderer.clear_depth();
        let (hw, hh) = (half_w, half_h);
        let v = |x: i32, y: i32, z: i32, u: i32, vv: i32| Vertex { pos: Vec3::new(x, y, z), rgb: 0xFF_FFFF, normal: Vec3::ZERO, u, v: vv };
        let front = [v(-hw, -hh, hw, 0, ONE), v(hw, -hh, hw, ONE, ONE), v(hw, hh, hw, ONE, 0), v(-hw, hh, hw, 0, 0)];
        let side = if dir >= 0 {
            [v(hw, -hh, hw, 0, ONE), v(hw, -hh, -hw, ONE, ONE), v(hw, hh, -hw, ONE, 0), v(hw, hh, hw, 0, 0)]
        } else {
            [v(-hw, -hh, -hw, 0, ONE), v(-hw, -hh, hw, ONE, ONE), v(-hw, hh, hw, ONE, 0), v(-hw, hh, -hw, 0, 0)]
        };
        let idx = [0u32, 1, 2, 0, 2, 3];
        // a quarter turn is ONE / 4; the cube turns away from the new side
        let angle = -(if dir >= 0 { 1 } else { -1 }) * ((t as i64 * (ONE as i64 / 4)) >> 16) as i32;
        let xf = Transform { rot: Vec3::new(0, angle, 0), scale: ONE, pos: Vec3::ZERO };
        let Some(mut canvas) = Canvas::new(&mut self.out, w, h, w) else { return };
        for (face, pixels) in [(&front, &self.a), (&side, &self.b)] {
            let Some(view) = View::new(pixels, w, h, w) else { continue };
            let Some(tex) = Texture::new(view, false) else { continue };
            let mesh = Mesh { vertices: face, indices: Some(&idx) };
            let _ = self.renderer.draw_mesh(&mut canvas, &mesh, &xf, 0, Some(&tex));
        }
    }
}

/// Time to progress: `ONE` at the end.
pub fn progress(start: u64, ms: u64, now: u64) -> i32 {
    if ms == 0 || now >= start.saturating_add(ms) {
        return ONE;
    }
    (now.saturating_sub(start) * ONE as u64 / ms) as i32
}

/// Slow at both ends: 3t^2 - 2t^3 on 0..`ONE`.
pub fn ease(t: i32) -> i32 {
    let t = t.clamp(0, ONE) as i64;
    let one = ONE as i64;
    ((t * t / one) * (3 * one - 2 * t) / one) as i32
}

/// The rectangle `t` (0..`ONE`) of the way from `a` to `b`.
pub fn lerp_rect(a: Rect, b: Rect, t: i32) -> Rect {
    let l = |x: i32, y: i32| (x as i64 + ((y as i64 - x as i64) * t as i64 >> 16)) as i32;
    Rect::new(l(a.x, b.x), l(a.y, b.y), l(a.w, b.w), l(a.h, b.h))
}

/// `win` made `percent` of its size, with the same centre.
pub fn scaled(win: Rect, percent: i32) -> Rect {
    let (w, h) = (win.w * percent / 100, win.h * percent / 100);
    Rect::new(win.x + (win.w - w) / 2, win.y + (win.h - h) / 2, w, h)
}

/// Draws the part `src_rect` of the picture `src` (`w` x `h`) stretched into `dst` over `out`,
/// `alpha` (0-255) opaque. Everything is clipped.
fn draw_sprite(out: &mut [u32], w: usize, h: usize, src: &[u32], src_rect: Rect, dst: Rect, alpha: u8) {
    let src_rect = src_rect.intersect(&Rect::new(0, 0, w as i32, h as i32));
    if dst.w <= 0 || dst.h <= 0 || src_rect.is_empty() || alpha == 0 || out.len() < w * h || src.len() < w * h {
        return;
    }
    let clip = dst.intersect(&Rect::new(0, 0, w as i32, h as i32));
    for y in clip.y..clip.y + clip.h {
        let sy = src_rect.y + ((y - dst.y) as i64 * src_rect.h as i64 / dst.h as i64) as i32;
        let sy = sy.clamp(src_rect.y, src_rect.y + src_rect.h - 1) as usize;
        for x in clip.x..clip.x + clip.w {
            let sx = src_rect.x + ((x - dst.x) as i64 * src_rect.w as i64 / dst.w as i64) as i32;
            let sx = sx.clamp(src_rect.x, src_rect.x + src_rect.w - 1) as usize;
            let at = y as usize * w + x as usize;
            out[at] = if alpha == 255 { src[sy * w + sx] & 0xFF_FFFF } else { blend(out[at], src[sy * w + sx], alpha) };
        }
    }
}

/// Self-test: the easing, the rectangles, a sprite film starts as one picture and ends as the
/// other, and the cube film does too (its middle shows both). Pure but for the heap.
pub fn check() {
    assert_eq!(ease(0), 0);
    assert_eq!(ease(ONE), ONE);
    assert_eq!(ease(ONE / 2), ONE / 2);
    assert!(ease(ONE / 10) < ONE / 10 && ease(ONE * 9 / 10) > ONE * 9 / 10, "slow at both ends");
    assert_eq!(progress(100, 200, 100), 0);
    assert_eq!(progress(100, 200, 200), ONE / 2);
    assert_eq!(progress(100, 200, 300), ONE);
    let (a, b) = (Rect::new(0, 0, 100, 40), Rect::new(100, 200, 20, 8));
    assert_eq!(lerp_rect(a, b, 0), a);
    assert_eq!(lerp_rect(a, b, ONE), b);
    assert_eq!(scaled(Rect::new(10, 10, 100, 100), 50), Rect::new(35, 35, 50, 50));
    assert!(Level::from_name("ALL") == Some(Level::All) && Level::from_name("nope").is_none());
    assert!(Level::All.cube() && !Level::Windows.cube() && Level::Windows.windows() && !Level::Off.windows());
    assert_eq!(Level::All.toggled(), Level::Off);
    assert_eq!(Level::Off.toggled(), Level::All);
    assert_eq!(Level::Windows.toggled(), Level::All);

    let region = Rect::new(8, 4, 64, 48);
    let n = 64 * 48;
    let win = Rect::new(24, 16, 32, 24);
    // the picture without the window, and with it (it differs only inside the window)
    let pa = alloc::vec![0x0010_2030u32; n];
    let mut pb = pa.clone();
    for y in 0..24usize {
        for x in 0..32usize {
            pb[(16 - 4 + y) * 64 + (24 - 8 + x)] = 0x00A0_B0C0;
        }
    }
    // a window opening: nothing of it at first, all of it at the end
    let kind = Kind::Sprite { win, to: scaled(win, POP_PERCENT), appear: true };
    let mut e = Effect::new(kind, region, pa.clone(), pb.clone(), 1000, WINDOW_MS).expect("memory for a film");
    e.frame(1000);
    assert_eq!(e.pixels(), &pa[..], "an opening window starts as the picture before");
    e.frame(1000 + WINDOW_MS);
    assert_eq!(e.pixels(), &pb[..], "and ends as the picture after");
    e.frame(1000 + WINDOW_MS / 2);
    let mid = e.pixels()[(16 - 4 + 12) * 64 + (24 - 8 + 16)];
    assert!(mid != 0x0010_2030 && mid != 0x00A0_B0C0, "half way it is part of both: {mid:#x}");
    // a window closing is the reverse
    let kind = Kind::Sprite { win, to: scaled(win, POP_PERCENT), appear: false };
    let mut e = Effect::new(kind, region, pb.clone(), pa.clone(), 0, WINDOW_MS).expect("memory for a film");
    e.frame(0);
    assert_eq!(e.pixels(), &pb[..], "a closing window starts as the picture before");
    e.frame(WINDOW_MS);
    assert_eq!(e.pixels(), &pa[..], "and ends as the picture after");
    // the cube: the first frame shows the old picture, the last the new one, in the middle both
    let mut e = Effect::new(Kind::Cube { dir: 1 }, region, pa.clone(), pb.clone(), 0, CUBE_MS).expect("memory for a film");
    e.frame(0);
    let centre = (24 * 64) + 32;
    assert_eq!(e.pixels()[centre], 0x0010_2030, "the cube starts on the old picture");
    e.frame(CUBE_MS);
    assert_eq!(e.pixels()[centre], 0x00A0_B0C0, "and ends on the new one");
    e.frame(CUBE_MS / 2);
    let (mut old, mut new) = (0, 0);
    for &p in e.pixels() {
        if p == 0x0010_2030 {
            old += 1;
        } else if p == 0x00A0_B0C0 {
            new += 1;
        }
    }
    assert!(old > 100 && new > 100, "half way both faces show: {old} old, {new} new pixels");
}
