//! The 3D Demo (`3d`, Start > 3D Demo): a lit, shaded, depth-buffered scene that spins by itself
//! in a window of its own, drawn by the software renderer `gfx::g3d` into the window's pixel layer.
//!
//! The window's client is the viewport (all the rows but the last) and a status row of cells. The
//! scene is drawn into a bitmap the size of the viewport (or half of it, each pixel doubled when
//! it goes up: `half`, by hand with R, or by itself when the frame rate stays under 15) and sent
//! to the layer row by row.
//!
//! `Demo` is the pure part: the camera, the keys and mouse, the status text and the drawing of one
//! frame into a bitmap, so the self-tests drive it without a screen. `run` is the window's task:
//! it measures the viewport, draws a frame when one is due (50 a second at most; 10 when its window
//! is not the focused one) and waits for keys and mouse events in between.

use crate::input::{self, Key};
use crate::mouse::{self, Action, Button, Event};
use crate::theme::{self, Item};
use crate::{console, heap, picture, pit, task};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::fixed::{cos, mul, sin, Vec3, ONE};
use gfx::g3d::{self, shapes, Camera, Light, Mesh, Renderer, Texture, Transform, Vertex, NORMALS, SMOOTH, WIREFRAME};
use gfx::Bitmap;

/// The window's title (the task's name).
pub const TITLE: &str = "3D Demo";
/// The window's client in cells: a 640 x 480 u viewport and a status row (a window of 648 x 528 u).
pub const GRID: (usize, usize) = (80, 31);

/// How far an arrow key turns the camera: 5 degrees.
pub const STEP: i32 = ONE / 72;
/// A mouse drag turns the camera by one turn for this many pixels.
pub const DRAG_PIXELS: i64 = 720;
/// The camera may not look from further up or down than this (75 degrees).
pub const MAX_PITCH: i32 = ONE * 5 / 24;
/// The nearest and furthest the camera goes from what it looks at (16.16).
pub const MIN_DIST: i32 = ONE * 3 / 2;
pub const MAX_DIST: i32 = ONE * 16;
pub const START_DIST: i32 = ONE * 4;
/// How far the camera's target may be moved from the origin, per axis.
pub const MAX_PAN: i32 = ONE * 8;
/// The spin: one turn in this many milliseconds.
pub const SPIN_MS: i64 = 10_000;
/// Timer ticks between two frames in the focused window and in the others (100 ticks a second).
pub(crate) const FOCUS_TICKS: u64 = 2;
pub(crate) const IDLE_TICKS: u64 = 10;
/// Under this many frames a second the render size is halved by itself (twice in a row).
pub const SLOW_FPS: u32 = 15;
/// How long frames are counted for the rate, in milliseconds.
pub const RATE_MS: u64 = 500;

/// The scenes of the keys 1 to 5.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scene {
    Cube,
    Pyramid,
    Torus,
    Sphere,
    /// The cube with a checkerboard texture.
    Textured,
}

impl Scene {
    pub const ALL: [Scene; 5] = [Scene::Cube, Scene::Pyramid, Scene::Torus, Scene::Sphere, Scene::Textured];

    /// The scene of key `1` to `5`.
    pub fn from_digit(c: u8) -> Option<Scene> {
        Scene::ALL.get(usize::from(c.wrapping_sub(b'1'))).copied()
    }

    /// `cube`, `pyramid`, `torus`, `sphere`, `texture` (or `textured`, `checker`), or a digit.
    pub fn from_name(name: &str) -> Option<Scene> {
        match name.as_bytes() {
            [c] => Scene::from_digit(*c),
            _ => match name {
                "cube" => Some(Scene::Cube),
                "pyramid" => Some(Scene::Pyramid),
                "torus" => Some(Scene::Torus),
                "sphere" => Some(Scene::Sphere),
                "texture" | "textured" | "checker" => Some(Scene::Textured),
                _ => None,
            },
        }
    }

    /// Smooth shading is the start for the round shapes, flat for the flat-faced ones.
    fn smooth(self) -> bool {
        matches!(self, Scene::Torus | Scene::Sphere)
    }

    /// The model's tilt about X before it spins about Y (turns, 16.16): the torus lies on its
    /// side so that the spin shows.
    fn tilt(self) -> i32 {
        match self {
            Scene::Cube | Scene::Pyramid | Scene::Textured => 0,
            Scene::Torus => ONE / 6,
            Scene::Sphere => ONE / 16,
        }
    }
}

/// The colours a scene is drawn in, as `0x00RRGGBB`: the theme's accent, the 3D Demo's own icon
/// colour, and the background of the viewport (the editors').
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Colors {
    pub accent: u32,
    pub second: u32,
    pub bg: u32,
}

fn pack([r, g, b]: [u8; 3]) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

impl Colors {
    pub fn current() -> Colors {
        let t = theme::current();
        Colors {
            accent: pack(t.accent),
            second: pack(t.palette[(t.attr(Item::Icon3d) & 15) as usize]),
            bg: pack(t.palette[(t.attr(Item::Editor) >> 4 & 15) as usize]),
        }
    }

    /// Halfway between the accent and the second colour.
    fn mix(&self) -> u32 {
        let half = |s: u32| (((self.accent >> s & 0xFF) + (self.second >> s & 0xFF)) / 2) << s;
        half(16) | half(8) | half(0)
    }
}

/// A scene's triangles, ready to draw.
pub struct Model {
    verts: Vec<Vertex>,
    indices: Vec<u32>,
    texture: Option<Bitmap>,
}

fn small(verts: &[Vertex], indices: &[u32]) -> Option<(Vec<Vertex>, Vec<u32>)> {
    let mut v = heap::try_with_capacity(verts.len())?;
    v.extend_from_slice(verts);
    let mut i = heap::try_with_capacity(indices.len())?;
    i.extend_from_slice(indices);
    Some((v, i))
}

impl Model {
    /// The scene in `colors`; `None` if the memory is not there.
    pub fn build(scene: Scene, colors: &Colors) -> Option<Model> {
        let (a, b, m) = (colors.accent, colors.second, colors.mix());
        let mut texture = None;
        let (verts, indices) = match scene {
            // faces +X, -X, +Y, -Y, +Z, -Z: three colours, so any three that show differ
            Scene::Cube => {
                let (v, i) = shapes::cube([a, a, b, b, m, m]);
                small(&v, &i)?
            }
            Scene::Textured => {
                let (v, i) = shapes::cube([0xFF_FFFF; 6]);
                texture = Some(shapes::checkerboard(64, 8, a, b)?);
                small(&v, &i)?
            }
            // the four sides and the base
            Scene::Pyramid => {
                let (v, i) = shapes::pyramid([a, b, a, b, m]);
                small(&v, &i)?
            }
            Scene::Torus => shapes::torus(ONE, ONE * 2 / 5, 20, 15, a)?,
            // four bands around the axis, so the spin shows
            Scene::Sphere => {
                let slices = 22usize;
                let (mut verts, indices) = shapes::sphere(ONE * 13 / 10, 12, slices, a)?;
                for (n, vert) in verts.iter_mut().enumerate() {
                    let slice = n % (slices + 1);
                    vert.rgb = if slice * 4 / slices % 2 == 0 { a } else { b };
                }
                (verts, indices)
            }
        };
        Some(Model { verts, indices, texture })
    }

    /// Triangles in the model (before culling).
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
}

/// What the demo's state is: the camera, the scene and the switches. Pure.
#[derive(Clone, Debug)]
pub struct Demo {
    pub scene: Scene,
    /// Turns about the target (16.16): `yaw` 0 looks from +Z, `pitch` > 0 from above.
    pub yaw: i32,
    pub pitch: i32,
    pub dist: i32,
    pub target: Vec3,
    /// The model's spin about Y (turns, 16.16, only the low 16 bits count).
    pub spin: i32,
    pub spinning: bool,
    pub smooth: bool,
    pub wire: bool,
    /// The light turns with the camera (the default), or stays where it is in the world.
    pub light_follows: bool,
    /// Drawing at half the viewport's size.
    pub half: bool,
    /// The user chose the render size (R): it is no longer changed by itself.
    pub manual: bool,
    /// The scene was changed: the model has to be built again.
    pub rebuild: bool,
    /// The picture is out of date.
    pub dirty: bool,
    /// The viewport in pixels.
    pub view: (usize, usize),
    /// Triangles the last frame drew.
    pub tris: u32,
    /// What the status row shows of it: taken when the rate is worked out, so the row changes
    /// twice a second, not with every frame.
    pub shown_tris: u32,
    /// Frames a second over the last measuring time, or 0 before the first.
    pub fps: u32,
    /// `Some(why)`: the last frame could not be drawn.
    pub problem: Option<&'static str>,
    drag: Option<(Button, i32, i32)>,
    last_ms: Option<u64>,
    frames: u32,
    frames_from: u64,
    slow: u32,
}

impl Demo {
    pub fn new(scene: Scene) -> Demo {
        Demo {
            scene,
            yaw: 0,
            pitch: ONE / 10,
            dist: START_DIST,
            target: Vec3::ZERO,
            spin: 0,
            spinning: true,
            smooth: scene.smooth(),
            wire: false,
            light_follows: true,
            half: false,
            manual: false,
            rebuild: false,
            dirty: true,
            view: (0, 0),
            tris: 0,
            shown_tris: 0,
            fps: 0,
            problem: None,
            drag: None,
            last_ms: None,
            frames: 0,
            frames_from: 0,
            slow: 0,
        }
    }

    pub fn set_scene(&mut self, scene: Scene) {
        if scene != self.scene {
            self.scene = scene;
            self.smooth = scene.smooth();
            self.rebuild = true;
        }
        self.dirty = true;
    }

    /// The camera, light and model back to the start (the scene and the switches stay).
    pub fn reset_view(&mut self) {
        let fresh = Demo::new(self.scene);
        self.yaw = fresh.yaw;
        self.pitch = fresh.pitch;
        self.dist = fresh.dist;
        self.target = fresh.target;
        self.dirty = true;
    }

    /// Sets the viewport's size in pixels.
    pub fn set_view(&mut self, view: (usize, usize)) {
        if view != self.view {
            self.view = view;
            self.dirty = true;
        }
    }

    /// The size the picture is drawn at: the viewport's, or half of it.
    pub fn render_size(&self) -> (usize, usize) {
        let (w, h) = self.view;
        if self.half {
            (w.div_ceil(2).max(1), h.div_ceil(2).max(1))
        } else {
            (w.max(1), h.max(1))
        }
    }

    // --- Input ---

    pub(crate) fn orbit(&mut self, yaw: i32, pitch: i32) {
        self.yaw = self.yaw.wrapping_add(yaw) & (ONE - 1);
        self.pitch = self.pitch.saturating_add(pitch).clamp(-MAX_PITCH, MAX_PITCH);
        self.dirty = true;
    }

    pub(crate) fn zoom(&mut self, closer: bool) {
        let d = self.dist as i64;
        let d = if closer { d * 7 / 8 } else { d * 8 / 7 };
        self.dist = d.clamp(MIN_DIST as i64, MAX_DIST as i64) as i32;
        self.dirty = true;
    }

    /// Moves the target by `dx` pixels to the camera's right and `dy` pixels up.
    pub(crate) fn pan(&mut self, dx: i32, dy: i32) {
        let h = self.view.1.max(1) as i64;
        // the world size of a pixel at the target: 2 * dist * tan(30 degrees) / height
        let per_pixel = ((self.dist as i64 * 75_674) >> 16) / h;
        let (sy, cy) = (sin(self.yaw) as i64, cos(self.yaw) as i64);
        let (sp, cp) = (sin(self.pitch) as i64, cos(self.pitch) as i64);
        let right = [cy, 0, -sy];
        let up = [-(sp * sy >> 16), cp, -(sp * cy >> 16)];
        let (mx, my) = (dx as i64 * per_pixel, dy as i64 * per_pixel);
        let moved = |t: i32, k: usize| (t as i64 + ((right[k] * mx + up[k] * my) >> 16)).clamp(-(MAX_PAN as i64), MAX_PAN as i64) as i32;
        self.target = Vec3::new(moved(self.target.x, 0), moved(self.target.y, 1), moved(self.target.z, 2));
        self.dirty = true;
    }

    /// Applies one key or mouse event. Returns false to close the window.
    pub fn handle(&mut self, key: Key) -> bool {
        match key {
            Key::Close | Key::Ctrl(b'q') | Key::Char(b'q' | b'Q') => return false,
            Key::Left => self.orbit(-STEP, 0),
            Key::Right => self.orbit(STEP, 0),
            Key::Up => self.orbit(0, STEP),
            Key::Down => self.orbit(0, -STEP),
            Key::Char(b'+' | b'=') => self.zoom(true),
            Key::Char(b'-' | b'_') => self.zoom(false),
            Key::Char(b' ') => {
                self.spinning = !self.spinning;
                self.last_ms = None;
                self.frames = 0;
                self.fps = 0;
                self.dirty = true;
            }
            Key::Char(b's' | b'S') => {
                self.smooth = !self.smooth;
                self.dirty = true;
            }
            Key::Char(b'w' | b'W') => {
                self.wire = !self.wire;
                self.dirty = true;
            }
            Key::Char(b'l' | b'L') => {
                self.light_follows = !self.light_follows;
                self.dirty = true;
            }
            Key::Char(b'r' | b'R') => {
                self.half = !self.half;
                self.manual = true;
                self.slow = 0;
                self.dirty = true;
            }
            Key::Char(c @ b'1'..=b'5') => {
                if let Some(scene) = Scene::from_digit(c) {
                    self.set_scene(scene);
                }
            }
            Key::Home => self.reset_view(),
            Key::Mouse(event) => self.mouse(event),
            _ => {}
        }
        true
    }

    /// A drag with the left button orbits, with the right or middle one pans; the wheel zooms
    /// (away from the user, scrolling up, is closer).
    pub fn mouse(&mut self, e: Event) {
        let (x, y) = (e.x as i32, e.y as i32);
        match e.action {
            Action::Down(button) => {
                if self.drag.is_none() {
                    self.drag = Some((button, x, y));
                }
            }
            Action::Up(button) => {
                if self.drag.is_some_and(|(b, _, _)| b == button) {
                    self.drag = None;
                }
            }
            Action::Move => {
                let Some((button, x0, y0)) = self.drag else { return };
                if !e.held(button) {
                    self.drag = None;
                    return;
                }
                self.drag = Some((button, x, y));
                let (dx, dy) = (x - x0, y - y0);
                if button == Button::Left {
                    let turn = |d: i32| (d as i64 * ONE as i64 / DRAG_PIXELS) as i32;
                    self.orbit(-turn(dx), turn(dy));
                } else {
                    self.pan(-dx, dy);
                }
            }
            Action::Wheel(notches) => {
                for _ in 0..notches.unsigned_abs().min(8) {
                    self.zoom(notches < 0);
                }
            }
        }
    }

    // --- Time ---

    /// True while the picture changes by itself.
    pub fn animating(&self) -> bool {
        self.spinning
    }

    /// Moves the spin on to `now_ms`.
    pub fn advance(&mut self, now_ms: u64) {
        if self.spinning {
            if let Some(last) = self.last_ms {
                let step = (now_ms.saturating_sub(last) as i64 * ONE as i64 / SPIN_MS) as i32;
                self.spin = self.spin.wrapping_add(step) & (ONE - 1);
            }
            self.last_ms = Some(now_ms);
        }
    }

    /// Counts a frame drawn at `now_ms`; every half second the rate is worked out, and two slow
    /// ones in a row halve the render size (unless the user chose it). `focused`: the window has
    /// the keyboard; the others draw less often on purpose, so their rate says nothing.
    pub fn note_frame(&mut self, now_ms: u64, focused: bool) {
        if !focused {
            self.frames = 0;
            self.slow = 0;
            return;
        }
        // frames drawn for a key or the mouse while paused say nothing about the speed
        if !self.spinning {
            return;
        }
        if self.frames == 0 {
            self.frames_from = now_ms;
        }
        self.frames += 1;
        let elapsed = now_ms.saturating_sub(self.frames_from);
        if elapsed >= RATE_MS {
            self.fps = (self.frames as u64 * 1000 / elapsed.max(1)) as u32;
            self.shown_tris = self.tris;
            self.frames = 0;
            if self.fps < SLOW_FPS && !self.half && !self.manual {
                self.slow += 1;
                if self.slow >= 2 {
                    self.half = true;
                    self.dirty = true;
                }
            } else {
                self.slow = 0;
            }
        }
    }

    // --- The picture ---

    pub fn camera(&self) -> Camera {
        let (sy, cy) = (sin(self.yaw), cos(self.yaw));
        let (sp, cp) = (sin(self.pitch), cos(self.pitch));
        let offset = Vec3::new(mul(self.dist, mul(cp, sy)), mul(self.dist, sp), mul(self.dist, mul(cp, cy)));
        let t = self.target;
        Camera {
            pos: Vec3::new(t.x.saturating_add(offset.x), t.y.saturating_add(offset.y), t.z.saturating_add(offset.z)),
            target: t,
            fov: ONE / 6,
            near: ONE / 10,
            far: ONE * 100,
        }
    }

    /// One light from the upper left in front, turning with the camera about Y or fixed.
    pub fn light(&self) -> Light {
        let (x, z) = (-ONE, ONE);
        let dir = if self.light_follows {
            let (s, c) = (sin(self.yaw), cos(self.yaw));
            Vec3::new(mul(x, c) + mul(z, s), ONE, mul(z, c) - mul(x, s))
        } else {
            Vec3::new(x, ONE, z)
        };
        Light { dir, ambient: ONE * 3 / 10, diffuse: ONE * 7 / 10 }
    }

    pub fn transform(&self) -> Transform {
        Transform { rot: Vec3::new(self.scene.tilt(), self.spin, 0), scale: ONE, pos: Vec3::ZERO }
    }

    fn flags(&self) -> u32 {
        let mut flags = NORMALS;
        if self.smooth {
            flags |= SMOOTH;
        }
        if self.wire {
            flags |= WIREFRAME;
        }
        flags
    }

    /// Draws the scene into `frame` (cleared first); returns the triangles drawn.
    pub fn render(&mut self, renderer: &mut Renderer, frame: &mut Bitmap, model: &Model, colors: &Colors) -> Result<u32, g3d::Error> {
        frame.pixels_mut().fill(colors.bg);
        renderer.set_camera(self.camera());
        renderer.set_light(self.light());
        renderer.clear_depth();
        let texture = model.texture.as_ref().and_then(|t| Texture::new(t.view(), true));
        let mesh = Mesh { vertices: &model.verts, indices: Some(&model.indices) };
        let drawn = renderer.draw_mesh(&mut frame.canvas(), &mesh, &self.transform(), self.flags(), texture.as_ref())?;
        self.tris = drawn;
        Ok(drawn)
    }

    // --- The status row ---

    /// The triangle count the status row shows: the last frame's when paused (it only changes with
    /// a key), else the one taken with the rate.
    fn tris_shown(&self) -> u32 {
        if self.spinning {
            self.shown_tris
        } else {
            self.tris
        }
    }

    /// The shading's name as the status row shows it.
    pub fn shading(&self) -> &'static str {
        if self.wire {
            "wireframe"
        } else if self.smooth {
            "smooth"
        } else {
            "flat"
        }
    }

    /// The status row for `cols` cells: the numbers on the left, the keys on the right if they
    /// fit.
    pub fn status(&self, cols: usize) -> String {
        let (w, h) = self.render_size();
        let mut left = if let Some(why) = self.problem {
            format!("{why}")
        } else {
            let rate = if !self.spinning {
                String::from("paused")
            } else if self.fps == 0 {
                String::from("- fps")
            } else {
                format!("{} fps", self.fps)
            };
            format!("{rate}  {} tris  {}  {w}x{h}", self.tris_shown(), self.shading())
        };
        if self.half {
            left.push_str("  half resolution");
        }
        if !self.light_follows {
            left.push_str("  light fixed");
        }
        // the keys, as many as fit (the whole list, then shorter ones): the orbit keys are the
        // ones a user needs first, so they go last, and the rarely used ones (R, S, W) first
        const HINTS: [&str; 5] = [
            "arrows orbit  +/- zoom  S shade  W wire  R half  Q close",
            "arrows orbit  +/- zoom  S shade  W wire  Q close",
            "arrows orbit  +/- zoom  Q close",
            "arrows orbit  Q close",
            "arrows orbit",
        ];
        let mut out = left;
        if let Some(hints) = HINTS.iter().find(|h| out.len() + 2 + h.len() <= cols) {
            while out.len() + hints.len() < cols {
                out.push(' ');
            }
            out.push_str(hints);
        }
        out.truncate(cols);
        out
    }
}

// --- The window's task ---

/// Sends `frame` to the window's layer at the viewport's top left, doubling each pixel when it
/// was drawn at half size. False if the window has no layer (or it was just replaced).
pub(crate) fn upload(frame: &Bitmap, view: (usize, usize), half: bool) -> bool {
    let (w, h) = view;
    let fw = frame.width();
    if !half {
        for y in 0..h.min(frame.height()) {
            let Some(row) = frame.pixels().get(y * fw..(y + 1) * fw) else { return false };
            if !console::draw_pixels(0, y, &row[..w.min(fw)]) {
                return false;
            }
        }
        return true;
    }
    let Some(mut line) = heap::try_vec(w, 0u32) else { return false };
    let mut from = usize::MAX;
    for y in 0..h {
        let src = y / 2;
        if src >= frame.height() {
            break;
        }
        if src != from {
            from = src;
            let Some(row) = frame.pixels().get(src * fw..(src + 1) * fw) else { return false };
            for (x, px) in line.iter_mut().enumerate() {
                *px = row.get(x / 2).copied().unwrap_or(0);
            }
        }
        if !console::draw_pixels(0, y, &line) {
            return false;
        }
    }
    true
}

/// Makes `frame` the size the demo draws at; false (with `demo.problem` set) if the memory for
/// it is not there. Tries half size before giving up.
pub(crate) fn fit_frame(demo: &mut Demo, frame: &mut Option<Bitmap>) -> bool {
    loop {
        let (w, h) = demo.render_size();
        if frame.as_ref().is_some_and(|f| (f.width(), f.height()) == (w, h)) {
            return true;
        }
        *frame = None;
        // the picture and the renderer's depth buffer
        if picture::fits(w.saturating_mul(h).saturating_mul(8)) {
            if let Some(bitmap) = Bitmap::try_new(w, h, 0) {
                *frame = Some(bitmap);
                demo.problem = None;
                return true;
            }
        }
        if demo.half {
            demo.problem = Some("not enough memory for the picture");
            return false;
        }
        demo.half = true;
    }
}

/// The window's task: runs until the window is closed.
pub fn run(scene: Scene) {
    let _quit = crate::wm::quit_by_key();
    // Drags and the wheel come here, relative to the window.
    let _grab = mouse::grab(mouse::Use::Pointer);
    let mut demo = Demo::new(scene);
    let mut colors = Colors::current();
    let mut model = Model::build(demo.scene, &colors);
    let mut renderer = Renderer::new();
    let mut frame: Option<Bitmap> = None;
    let mut generation = u64::MAX;
    let mut status = String::new();
    let mut due = 0u64;
    console::set_cursor_visible(false);
    loop {
        if console::generation() != generation {
            // A new mode, theme or window size: measure again and draw everything again.
            generation = console::generation();
            colors = Colors::current();
            model = Model::build(demo.scene, &colors);
            demo.rebuild = false;
            let (cols, rows) = (console::cols(), console::rows());
            let cell = console::cell_px();
            demo.set_view((cols * cell.0, rows.saturating_sub(1) * cell.1));
            for row in 0..rows.saturating_sub(1) {
                console::draw_row(row, b"", console::Style::Normal);
            }
            status.clear();
            demo.dirty = true;
            if demo.problem.is_some() && !demo.half {
                demo.problem = None;
            }
        }
        if demo.rebuild {
            demo.rebuild = false;
            model = Model::build(demo.scene, &colors);
        }
        let seen = (console::shows(), generation);
        let now = pit::ticks();
        if (demo.dirty || demo.animating()) && now >= due {
            due = now + if task::foreground() == task::current() { FOCUS_TICKS } else { IDLE_TICKS };
            demo.dirty = false;
            draw_frame(&mut demo, &mut renderer, &mut frame, model.as_ref(), &colors);
        }
        let rows = console::rows();
        if rows > 0 {
            let text = demo.status(console::cols());
            if text != status {
                console::draw_row(rows - 1, text.as_bytes(), console::Style::Inverse);
                status = text;
            }
        }
        let key = input::read_key_until(|| {
            console::shows() != seen.0 || console::generation() != seen.1 || (demo.animating() || demo.dirty) && pit::ticks() >= due
        });
        let Some(key) = key else { continue };
        if !demo.handle(key) {
            break;
        }
        // Everything that came in meanwhile (key repeat, mouse moves) before the next picture.
        while let Some(key) = input::try_read_key() {
            if !demo.handle(key) {
                return;
            }
        }
    }
}

/// Draws one frame and sends it to the window. Memory trouble goes into `demo.problem`.
fn draw_frame(demo: &mut Demo, renderer: &mut Renderer, frame: &mut Option<Bitmap>, model: Option<&Model>, colors: &Colors) {
    let Some(model) = model else {
        demo.problem = Some("not enough memory for the scene");
        return;
    };
    if demo.view.0 == 0 || demo.view.1 == 0 {
        return;
    }
    if !console::has_pixels() {
        demo.problem = Some("this window has no pixels (not enough memory)");
        return;
    }
    if !fit_frame(demo, frame) {
        renderer.free();
        return;
    }
    let Some(bitmap) = frame.as_mut() else { return };
    let now = pit::uptime_ms();
    demo.advance(now);
    match demo.render(renderer, bitmap, model, colors) {
        Ok(_) => {
            demo.problem = None;
            if !upload(bitmap, demo.view, demo.half) {
                // no layer yet, or it was made again meanwhile: the new generation draws again
                demo.dirty = true;
            }
        }
        Err(g3d::Error::NoMemory) => {
            // the depth buffer did not fit: half the size, or give up
            *frame = None;
            renderer.free();
            if demo.half {
                demo.problem = Some("not enough memory for the picture");
            } else {
                demo.half = true;
                demo.dirty = true;
            }
        }
        Err(_) => demo.problem = Some("the scene cannot be drawn"),
    }
    demo.note_frame(pit::uptime_ms(), task::foreground() == task::current());
}
