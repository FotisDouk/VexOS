//! The model viewer (`model [-w] file.obj`, Enter on an `.obj`): a window that shows a 3D model
//! from a Wavefront file, lit and depth-buffered, drawn by `gfx::g3d` into the window's pixel
//! layer.
//!
//! It shares its camera, its keys and its mouse with the 3D Demo (`demo3d::Demo`); this file adds
//! loading (`load`, with the refusals' wording), the four shadings, the info row and the files
//! next to the model (N and P). `Viewer` is the pure part, so the self-tests drive it without a
//! screen; `run` is the window's task.

use crate::demo3d::{self, Colors, Demo, Scene};
use crate::input::{self, Key};
use crate::mouse;
use crate::{console, fs, heap, picture, pit, task, viewer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::fixed::{ONE, Vec3};
use gfx::g3d::{self, Renderer, Transform, SMOOTH, WIREFRAME};
use gfx::obj::{self, Decimal};
use gfx::Bitmap;

/// The window's client: the same size as the 3D Demo's.
pub const GRID: (usize, usize) = demo3d::GRID;
/// The most a model file may be.
pub const MAX_FILE: usize = 256 * 1024 * 1024;
/// The model is drawn three times this size (the parser fits it in a unit box).
const SCALE: i32 = 3 * ONE;
/// How far W A S D move the model, in pixels per key.
const PAN_PIXELS: i32 = 24;

/// How the model is shaded (keys 1 to 4).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shading {
    Flat,
    Smooth,
    Wire,
    /// Solid, with its edges drawn over it.
    Both,
}

impl Shading {
    pub fn name(self) -> &'static str {
        match self {
            Shading::Flat => "flat",
            Shading::Smooth => "smooth",
            Shading::Wire => "wireframe",
            Shading::Both => "solid + wires",
        }
    }
}

/// What a key asks the window to do besides changing the picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Keep,
    Close,
    /// Open the next (`true`) or previous model of the folder.
    Neighbour(bool),
}

/// Why `path` could not be loaded: one line, without the `model: NAME: ` before it.
pub fn load(path: &str) -> Result<obj::Model, String> {
    let info = fs::with(|fs| fs.stat(path)).map_err(|e| match e {
        fs::FsError::Fs(kfs::Error::NotFound) => String::from("not found"),
        other => format!("{other}"),
    })?;
    if info.is_dir {
        return Err(String::from("is a folder"));
    }
    let size = info.size() as usize;
    if size > MAX_FILE {
        return Err(format!("{size} bytes is too big (at most {MAX_FILE})"));
    }
    if !picture::fits(size) {
        return Err(String::from("not enough memory"));
    }
    let data = fs::with(|fs| fs.read(path)).map_err(|e| format!("{e}"))?;
    let scanned = obj::scan(&data).map_err(|e| format!("{e}"))?;
    if !picture::fits(scanned.memory()) {
        return Err(String::from("not enough memory"));
    }
    let model = obj::parse(&data, heap::largest_free()).map_err(|e| format!("{e}"))?;
    Ok(model)
}

/// The state of the window: a model, a camera (the 3D Demo's), the shading and the switches.
pub struct Viewer {
    pub dir: String,
    pub name: String,
    pub model: obj::Model,
    pub demo: Demo,
    pub shading: Shading,
    pub info: bool,
    /// The `.obj` files of the folder, sorted, for N and P.
    names: Vec<String>,
    /// Shown in place of the status row until the next key: why N or P failed.
    pub notice: Option<String>,
}

fn start_shading(model: &obj::Model, wire: bool) -> Shading {
    if wire {
        Shading::Wire
    } else if model.has_normals() {
        Shading::Smooth
    } else {
        Shading::Flat
    }
}

impl Viewer {
    /// Loads `path` (absolute). `wire`: start as a wireframe.
    pub fn open(path: &str, wire: bool) -> Result<Viewer, String> {
        let model = load(path)?;
        let (dir, name) = match path.rsplit_once('/') {
            Some(("", n)) => (String::from("/"), String::from(n)),
            Some((d, n)) => (String::from(d), String::from(n)),
            None => (String::from("/"), String::from(path)),
        };
        let names = match fs::with(|fs| fs.read_dir(&dir)) {
            Ok(entries) => {
                let mut v: Vec<String> =
                    entries.into_iter().filter(|e| !e.is_dir && kfs::FileType::from_name(&e.name) == kfs::FileType::Model).map(|e| e.name).collect();
                v.sort();
                v
            }
            Err(_) => Vec::new(),
        };
        Ok(Viewer::with_model(&dir, &name, model, names, wire))
    }

    /// A viewer of a model already in memory (for the self-tests, and `open`).
    pub fn with_model(dir: &str, name: &str, model: obj::Model, names: Vec<String>, wire: bool) -> Viewer {
        let shading = start_shading(&model, wire);
        let mut demo = Demo::new(Scene::Cube);
        demo.spinning = false;
        let mut v = Viewer { dir: String::from(dir), name: String::from(name), model, demo, shading, info: false, names, notice: None };
        v.sync();
        v
    }

    /// Puts a newly loaded model in place of the old one, the view back to the start.
    pub fn replace(&mut self, name: &str, model: obj::Model) {
        self.shading = start_shading(&model, false);
        self.model = model;
        self.name = String::from(name);
        self.demo.reset_view();
        self.demo.spin = 0;
        self.sync();
    }

    /// The path of the neighbour model, if the folder has another.
    pub fn neighbour_path(&self, forward: bool) -> Option<(String, String)> {
        if self.names.len() < 2 {
            return None;
        }
        let at = viewer::neighbour(&self.names, &self.name, forward)?;
        let name = self.names.get(at)?.clone();
        let path = if self.dir == "/" { format!("/{name}") } else { format!("{}/{name}", self.dir) };
        Some((path, name))
    }

    fn sync(&mut self) {
        self.demo.smooth = self.shading == Shading::Smooth || (self.shading == Shading::Both && self.model.has_normals());
        self.demo.wire = self.shading == Shading::Wire;
        self.demo.dirty = true;
    }

    fn set_shading(&mut self, s: Shading) {
        self.shading = s;
        self.sync();
    }

    /// Applies a key or a mouse event.
    pub fn handle(&mut self, key: Key) -> Outcome {
        self.notice = None;
        match key {
            Key::Escape | Key::Close | Key::Ctrl(b'q') | Key::Char(b'q' | b'Q') => return Outcome::Close,
            Key::Char(b'1') => self.set_shading(Shading::Flat),
            Key::Char(b'2') => self.set_shading(Shading::Smooth),
            Key::Char(b'3') => self.set_shading(Shading::Wire),
            Key::Char(b'4') => self.set_shading(Shading::Both),
            Key::Char(b'w' | b'W') => self.demo.pan(0, PAN_PIXELS),
            Key::Char(b's' | b'S') => self.demo.pan(0, -PAN_PIXELS),
            Key::Char(b'a' | b'A') => self.demo.pan(-PAN_PIXELS, 0),
            Key::Char(b'd' | b'D') => self.demo.pan(PAN_PIXELS, 0),
            Key::Char(b'r' | b'R') => self.demo.reset_view(),
            Key::Char(b'i' | b'I') => {
                self.info = !self.info;
                self.demo.dirty = true;
            }
            Key::Char(b'n' | b'N') => return Outcome::Neighbour(true),
            Key::Char(b'p' | b'P') => return Outcome::Neighbour(false),
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Char(b'+' | b'=' | b'-' | b'_' | b' ') | Key::Home | Key::Mouse(_) => {
                self.demo.handle(key);
            }
            _ => {}
        }
        Outcome::Keep
    }

    /// The model's drawing transform: centred (the parser did that), three times its size, spinning.
    pub fn transform(&self) -> Transform {
        Transform { rot: Vec3::new(0, self.demo.spin, 0), scale: SCALE, pos: Vec3::ZERO }
    }

    /// Draws the model into `frame` (cleared first); returns the triangles drawn.
    pub fn render(&mut self, renderer: &mut Renderer, frame: &mut Bitmap, colors: &Colors) -> Result<u32, g3d::Error> {
        frame.pixels_mut().fill(colors.bg);
        renderer.set_camera(self.demo.camera());
        renderer.set_light(self.demo.light());
        renderer.clear_depth();
        let xf = self.transform();
        self.model.set_color(colors.accent);
        let mut canvas = frame.canvas();
        let drawn = match self.shading {
            Shading::Flat => self.model.draw(renderer, &mut canvas, &xf, 0)?,
            Shading::Smooth => self.model.draw(renderer, &mut canvas, &xf, SMOOTH)?,
            Shading::Wire => self.model.draw(renderer, &mut canvas, &xf, WIREFRAME)?,
            Shading::Both => {
                let solid = self.model.draw(renderer, &mut canvas, &xf, if self.demo.smooth { SMOOTH } else { 0 })?;
                self.model.set_color(colors.second);
                let wires = self.model.draw(renderer, &mut canvas, &xf, WIREFRAME);
                self.model.set_color(colors.accent);
                wires?;
                solid
            }
        };
        self.demo.tris = drawn;
        Ok(drawn)
    }

    /// The status row for `cols` cells: the numbers (or the info, after I) and the keys.
    pub fn status(&self, cols: usize) -> String {
        if let Some(why) = &self.notice {
            return truncated(why.clone(), cols);
        }
        if let Some(why) = self.demo.problem {
            return truncated(String::from(why), cols);
        }
        let mut out = if self.info {
            let info = self.model.info();
            let (min, max) = self.model.bounds();
            let size = |k: usize| Decimal(max[k].saturating_sub(min[k]));
            let rate = if self.demo.fps == 0 { String::from("- fps") } else { format!("{} fps", self.demo.fps) };
            format!("{}  {} vertices  {} triangles  box {} x {} x {}  {rate}", self.name, info.vertices, info.triangles, size(0), size(1), size(2))
        } else {
            let (w, h) = self.demo.render_size();
            format!("{}  {} tris  {}  {w}x{h}", self.name, self.demo.tris, self.shading.name())
        };
        const HINTS: [&str; 4] = [
            "arrows turn  WASD move  +/- zoom  1-4 shade  I info  N/P next  Q close",
            "arrows turn  +/- zoom  1-4 shade  I info  Q close",
            "arrows turn  +/- zoom  Q close",
            "arrows turn  Q close",
        ];
        if let Some(hints) = HINTS.iter().find(|h| out.len() + 2 + h.len() <= cols) {
            while out.len() + hints.len() < cols {
                out.push(' ');
            }
            out.push_str(hints);
        }
        truncated(out, cols)
    }
}

fn truncated(mut s: String, cols: usize) -> String {
    s.truncate(cols);
    s
}

// --- The window's task ---

/// Runs the window until it is closed.
pub fn run(mut view: Viewer) {
    let _quit = crate::wm::quit_by_key();
    let _grab = mouse::grab(mouse::Use::Pointer);
    let mut colors = Colors::current();
    let mut renderer = Renderer::new();
    let mut frame: Option<Bitmap> = None;
    let mut generation = u64::MAX;
    let mut status = String::new();
    let mut due = 0u64;
    console::set_cursor_visible(false);
    loop {
        if console::generation() != generation {
            generation = console::generation();
            colors = Colors::current();
            let (cols, rows) = (console::cols(), console::rows());
            let cell = console::cell_px();
            view.demo.set_view((cols * cell.0, rows.saturating_sub(1) * cell.1));
            for row in 0..rows.saturating_sub(1) {
                console::draw_row(row, b"", console::Style::Normal);
            }
            status.clear();
            view.demo.dirty = true;
            if view.demo.problem.is_some() && !view.demo.half {
                view.demo.problem = None;
            }
        }
        let seen = (console::shows(), generation);
        let now = pit::ticks();
        if (view.demo.dirty || view.demo.animating()) && now >= due {
            due = now + if task::foreground() == task::current() { demo3d::FOCUS_TICKS } else { demo3d::IDLE_TICKS };
            view.demo.dirty = false;
            draw_frame(&mut view, &mut renderer, &mut frame, &colors);
        }
        let rows = console::rows();
        if rows > 0 {
            let text = view.status(console::cols());
            if text != status {
                console::draw_row(rows - 1, text.as_bytes(), console::Style::Inverse);
                status = text;
            }
        }
        let key = input::read_key_until(|| {
            console::shows() != seen.0 || console::generation() != seen.1 || (view.demo.animating() || view.demo.dirty) && pit::ticks() >= due
        });
        let Some(key) = key else { continue };
        let mut next = Some(key);
        while let Some(key) = next {
            match view.handle(key) {
                Outcome::Close => return,
                Outcome::Neighbour(forward) => switch(&mut view, forward),
                Outcome::Keep => {}
            }
            // everything that came in meanwhile (key repeat, mouse moves) before the next picture
            next = input::try_read_key();
        }
    }
}

/// N or P: loads the next or previous model of the folder; if it cannot, says why and keeps the
/// one on show.
fn switch(view: &mut Viewer, forward: bool) {
    let Some((path, name)) = view.neighbour_path(forward) else {
        view.notice = Some(String::from("no other .obj file in this folder"));
        return;
    };
    match load(&path) {
        Ok(model) => {
            view.replace(&name, model);
            task::rename(task::current(), &name);
        }
        Err(why) => view.notice = Some(format!("{name}: {why}")),
    }
}

fn draw_frame(view: &mut Viewer, renderer: &mut Renderer, frame: &mut Option<Bitmap>, colors: &Colors) {
    if view.demo.view.0 == 0 || view.demo.view.1 == 0 {
        return;
    }
    if !console::has_pixels() {
        view.demo.problem = Some("this window has no pixels (not enough memory)");
        return;
    }
    if !demo3d::fit_frame(&mut view.demo, frame) {
        renderer.free();
        return;
    }
    let Some(bitmap) = frame.as_mut() else { return };
    let now = pit::uptime_ms();
    view.demo.advance(now);
    match view.render(renderer, bitmap, colors) {
        Ok(_) => {
            view.demo.problem = None;
            if !demo3d::upload(bitmap, view.demo.view, view.demo.half) {
                view.demo.dirty = true;
            }
        }
        Err(g3d::Error::NoMemory) => {
            *frame = None;
            renderer.free();
            if view.demo.half {
                view.demo.problem = Some("not enough memory for the picture");
            } else {
                view.demo.half = true;
                view.demo.dirty = true;
            }
        }
        Err(_) => view.demo.problem = Some("the model cannot be drawn"),
    }
    view.demo.note_frame(pit::uptime_ms(), task::foreground() == task::current());
}

/// Self-test (no screen): the keys, the shadings, the status row, the neighbours and the
/// refusals of `load`.
pub fn check() {
    const CUBE: &[u8] = b"v -1 -1 -1
v 1 -1 -1
v 1 1 -1
v -1 1 -1
v -1 -1 1
v 1 -1 1
v 1 1 1
v -1 1 1
f 1 3 2
f 1 4 3
f 5 6 7
f 5 7 8
f 1 2 6
f 1 6 5
f 2 3 7
f 2 7 6
f 3 4 8
f 3 8 7
f 4 1 5
f 4 5 8
";
    let model = obj::parse(CUBE, usize::MAX).expect("the cube parses");
    let names = alloc::vec![String::from("a.obj"), String::from("b.obj"), String::from("c.obj")];
    let mut v = Viewer::with_model("/models", "b.obj", model, names, false);
    assert_eq!(v.shading, Shading::Flat, "no normals: flat");
    assert_eq!(v.handle(Key::Char(b'2')), Outcome::Keep);
    assert_eq!((v.shading, v.demo.smooth, v.demo.wire), (Shading::Smooth, true, false));
    v.handle(Key::Char(b'3'));
    assert_eq!((v.shading, v.demo.wire), (Shading::Wire, true));
    v.handle(Key::Char(b'4'));
    assert_eq!(v.shading, Shading::Both);
    v.handle(Key::Char(b'1'));
    assert_eq!((v.shading, v.demo.smooth, v.demo.wire), (Shading::Flat, false, false));
    // turning, zooming, reset
    let (yaw, dist) = (v.demo.yaw, v.demo.dist);
    v.handle(Key::Left);
    assert!(v.demo.yaw != yaw);
    v.handle(Key::Char(b'+'));
    assert!(v.demo.dist < dist);
    v.handle(Key::Char(b'd'));
    assert!(v.demo.target != Vec3::ZERO || v.demo.view.1 == 0, "D moves it (once the viewport is known)");
    v.handle(Key::Char(b'r'));
    assert_eq!((v.demo.yaw, v.demo.dist), (0, demo3d::START_DIST));
    // the info row
    assert!(!v.status(80).contains("vertices"));
    v.handle(Key::Char(b'i'));
    let row = v.status(80);
    assert!(row.starts_with("b.obj  8 vertices  12 triangles  box 2 x 2 x 2"), "{row}");
    assert!(v.status(20).len() <= 20);
    // neighbours wrap
    assert_eq!(v.handle(Key::Char(b'n')), Outcome::Neighbour(true));
    assert_eq!(v.neighbour_path(true), Some((String::from("/models/c.obj"), String::from("c.obj"))));
    assert_eq!(v.neighbour_path(false).map(|p| p.1), Some(String::from("a.obj")));
    v.name = String::from("c.obj");
    assert_eq!(v.neighbour_path(true).map(|p| p.1), Some(String::from("a.obj")));
    // closing
    for key in [Key::Escape, Key::Close, Key::Ctrl(b'q'), Key::Char(b'q')] {
        assert_eq!(v.handle(key), Outcome::Close);
    }
    // the refusals
    assert_eq!(load("/no/such/model.obj").unwrap_err(), "not found");
    assert_eq!(load("/").unwrap_err(), "is a folder");
}
