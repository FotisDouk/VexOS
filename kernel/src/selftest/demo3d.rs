//! Self-tests of the 3D Demo (`demo3d.rs`) that need no screen: the scenes, the keys, the mouse,
//! the status row, the rule that halves the render size, and the pictures the scenes draw.

use crate::demo3d::{self, Colors, Demo, Model, Scene};
use crate::input::Key;
use crate::mouse::{Action, Button, Event};
use alloc::collections::BTreeSet;
use alloc::string::String;
use gfx::fixed::ONE;
use gfx::g3d::Renderer;
use gfx::Bitmap;

/// Colours that do not depend on the saved theme.
const COLORS: Colors = Colors { accent: 0xB794FF, second: 0x40D0D0, bg: 0x101018 };

fn mouse(action: Action, x: u16, y: u16, buttons: u8) -> Key {
    Key::Mouse(Event { action, x, y, dx: 0, dy: 0, buttons })
}

fn drawn(demo: &mut Demo, scene: Scene, size: (usize, usize)) -> (Bitmap, u32) {
    let model = Model::build(scene, &COLORS).expect("memory for a scene");
    let mut frame = Bitmap::try_new(size.0, size.1, 0).expect("memory for a picture");
    let mut renderer = Renderer::new();
    demo.set_view(size);
    let tris = demo.render(&mut renderer, &mut frame, &model, &COLORS).expect("the scene draws");
    (frame, tris)
}

fn colors_in(frame: &Bitmap) -> BTreeSet<u32> {
    frame.pixels().iter().copied().filter(|&p| p != COLORS.bg).collect()
}

fn sum(rgb: u32) -> u32 {
    (rgb >> 16 & 0xFF) + (rgb >> 8 & 0xFF) + (rgb & 0xFF)
}

pub fn run() {
    scenes_and_models();
    keys();
    mouse_and_wheel();
    status_row();
    render_size_rule();
    pictures();
    the_command();
}

fn scenes_and_models() {
    assert_eq!(Scene::from_name("cube"), Some(Scene::Cube));
    assert_eq!(Scene::from_name("pyramid"), Some(Scene::Pyramid));
    assert_eq!(Scene::from_name("torus"), Some(Scene::Torus));
    assert_eq!(Scene::from_name("sphere"), Some(Scene::Sphere));
    assert_eq!((Scene::from_name("texture"), Scene::from_name("checker")), (Some(Scene::Textured), Some(Scene::Textured)));
    assert_eq!((Scene::from_name("1"), Scene::from_name("4"), Scene::from_name("5")), (Some(Scene::Cube), Some(Scene::Sphere), Some(Scene::Textured)));
    assert_eq!((Scene::from_name("0"), Scene::from_name("6"), Scene::from_name("Cube"), Scene::from_name("")), (None, None, None, None));
    assert_eq!(Scene::from_digit(b'3'), Some(Scene::Torus));
    // the triangles: a cube 12, a pyramid 6 (four sides and a square base), a torus 600, a sphere 484
    let count = |scene| Model::build(scene, &COLORS).expect("memory for a scene").triangles();
    assert_eq!((count(Scene::Cube), count(Scene::Textured), count(Scene::Pyramid)), (12, 12, 6));
    assert_eq!((count(Scene::Torus), count(Scene::Sphere)), (600, 484));
    // the theme's colours: the accent, the 3D Demo's icon colour and the editors' background
    let now = Colors::current();
    let theme = crate::theme::current();
    assert_eq!(now.accent, (theme.accent[0] as u32) << 16 | (theme.accent[1] as u32) << 8 | theme.accent[2] as u32);
    let [r, g, b] = theme.palette[(theme.attr(crate::theme::Item::Editor) >> 4 & 15) as usize];
    assert_eq!(now.bg, (r as u32) << 16 | (g as u32) << 8 | b as u32);
}

fn keys() {
    let mut d = Demo::new(Scene::Cube);
    assert!(d.spinning && !d.wire && !d.smooth && d.light_follows && !d.half && !d.manual, "the start");
    assert_eq!((d.yaw, d.dist), (0, demo3d::START_DIST));
    assert!(Demo::new(Scene::Torus).smooth && Demo::new(Scene::Sphere).smooth, "the round scenes start smooth");
    // arrows orbit: left and right turn about Y (the turn wraps), up and down tilt, within 75 degrees
    d.dirty = false;
    assert!(d.handle(Key::Left));
    assert_eq!((d.yaw, d.dirty), (ONE - demo3d::STEP, true));
    d.handle(Key::Right);
    assert_eq!(d.yaw, 0);
    d.handle(Key::Right);
    assert_eq!(d.yaw, demo3d::STEP);
    let pitch = d.pitch;
    d.handle(Key::Up);
    assert_eq!(d.pitch, pitch + demo3d::STEP);
    for _ in 0..100 {
        d.handle(Key::Up);
    }
    assert_eq!(d.pitch, demo3d::MAX_PITCH, "no further than 75 degrees up");
    for _ in 0..200 {
        d.handle(Key::Down);
    }
    assert_eq!(d.pitch, -demo3d::MAX_PITCH, "and down");
    // zoom: + and = closer, - and _ further, within the limits
    let mut d = Demo::new(Scene::Cube);
    d.handle(Key::Char(b'+'));
    assert_eq!(d.dist, demo3d::START_DIST * 7 / 8);
    d.handle(Key::Char(b'='));
    assert!(d.dist < demo3d::START_DIST * 7 / 8);
    d.handle(Key::Char(b'-'));
    d.handle(Key::Char(b'_'));
    assert!((d.dist - demo3d::START_DIST).abs() < 8, "two steps each way come back");
    for _ in 0..100 {
        d.handle(Key::Char(b'+'));
    }
    assert_eq!(d.dist, demo3d::MIN_DIST);
    for _ in 0..100 {
        d.handle(Key::Char(b'-'));
    }
    assert_eq!(d.dist, demo3d::MAX_DIST);
    // the switches
    d.handle(Key::Char(b's'));
    assert!(d.smooth);
    d.handle(Key::Char(b'S'));
    assert!(!d.smooth);
    d.handle(Key::Char(b'w'));
    assert!(d.wire && d.shading() == "wireframe");
    d.handle(Key::Char(b'W'));
    assert!(!d.wire && d.shading() == "flat");
    d.handle(Key::Char(b'l'));
    assert!(!d.light_follows);
    d.handle(Key::Char(b'L'));
    assert!(d.light_follows);
    d.handle(Key::Char(b'r'));
    assert!(d.half && d.manual, "R halves the render size by hand");
    d.handle(Key::Char(b'R'));
    assert!(!d.half && d.manual);
    // Space pauses the spin: time passing changes nothing, and resuming does not jump
    let mut d = Demo::new(Scene::Cube);
    d.advance(0);
    d.advance(1000);
    assert_eq!(d.spin, ONE / 10, "one turn in 10 s");
    d.handle(Key::Char(b' '));
    assert!(!d.spinning && !d.animating());
    d.advance(5000);
    assert_eq!(d.spin, ONE / 10, "paused");
    d.handle(Key::Char(b' '));
    d.advance(9000);
    assert_eq!(d.spin, ONE / 10, "the first step after a pause only takes the time");
    d.advance(10_000);
    assert_eq!(d.spin, ONE / 10 + ONE / 10);
    // the scenes: 1 to 5 change the scene and the model has to be built again; the shading starts as the scene wants
    let mut d = Demo::new(Scene::Cube);
    d.handle(Key::Char(b'3'));
    assert_eq!((d.scene, d.rebuild, d.smooth), (Scene::Torus, true, true));
    d.rebuild = false;
    d.handle(Key::Char(b'3'));
    assert!(!d.rebuild, "the same scene again changes nothing");
    d.handle(Key::Char(b'5'));
    assert_eq!((d.scene, d.rebuild, d.smooth), (Scene::Textured, true, false));
    d.handle(Key::Char(b'6'));
    d.handle(Key::Char(b'x'));
    d.handle(Key::Enter);
    assert_eq!(d.scene, Scene::Textured, "other keys do nothing");
    // Home brings the view back, keeps the scene and the switches
    d.handle(Key::Left);
    d.handle(Key::Char(b'-'));
    d.handle(Key::Char(b'w'));
    d.handle(Key::Home);
    assert_eq!((d.yaw, d.dist, d.pitch), (0, demo3d::START_DIST, Demo::new(Scene::Cube).pitch));
    assert!(d.wire && d.scene == Scene::Textured);
    // closing
    assert!(!d.handle(Key::Char(b'q')) && !d.handle(Key::Char(b'Q')) && !d.handle(Key::Ctrl(b'q')) && !d.handle(Key::Close));
    assert!(d.handle(Key::Escape), "Esc never closes a window");
}

fn mouse_and_wheel() {
    let mut d = Demo::new(Scene::Cube);
    d.set_view((640, 480));
    // a move with no button held does nothing
    d.dirty = false;
    d.handle(mouse(Action::Move, 100, 100, 0));
    assert!(!d.dirty && d.yaw == 0);
    // the left button orbits: 72 pixels to the right is a tenth of a turn (the scene follows the pointer)
    let pitch = d.pitch;
    d.handle(mouse(Action::Down(Button::Left), 100, 100, 1));
    d.handle(mouse(Action::Move, 172, 100, 1));
    assert_eq!((d.yaw, d.pitch), (ONE - ONE / 10, pitch));
    d.handle(mouse(Action::Move, 172, 172, 1));
    assert_eq!(d.pitch, pitch + ONE / 10, "dragging down looks from higher up");
    d.handle(mouse(Action::Up(Button::Left), 172, 172, 0));
    let yaw = d.yaw;
    d.handle(mouse(Action::Move, 300, 300, 0));
    assert_eq!(d.yaw, yaw, "after the release it stops");
    // a lost release: a move with the button up ends the drag
    d.handle(mouse(Action::Down(Button::Left), 10, 10, 1));
    d.handle(mouse(Action::Move, 20, 10, 0));
    d.handle(mouse(Action::Move, 90, 10, 1));
    assert_eq!(d.yaw, yaw, "no drag any more");
    d.handle(mouse(Action::Up(Button::Left), 90, 10, 0));
    // the right and middle buttons pan: dragging left moves the target right, dragging up moves it down
    let mut d = Demo::new(Scene::Cube);
    d.set_view((640, 480));
    d.pitch = 0;
    d.handle(mouse(Action::Down(Button::Right), 300, 300, 2));
    d.handle(mouse(Action::Move, 250, 300, 2));
    assert!(d.target.x > 0 && d.target.y == 0 && d.target.z == 0, "{:?}", d.target);
    let x = d.target.x;
    d.handle(mouse(Action::Move, 250, 250, 2));
    assert!(d.target.y < 0 && d.target.x == x, "{:?}", d.target);
    d.handle(mouse(Action::Up(Button::Right), 250, 250, 0));
    assert_eq!(d.yaw, 0, "panning does not orbit");
    d.handle(mouse(Action::Down(Button::Middle), 0, 0, 4));
    d.handle(mouse(Action::Move, 0, 4000, 4));
    assert!(d.target.y.abs() <= demo3d::MAX_PAN, "the target stays near");
    // a drag started with one button is not changed by another
    let mut d = Demo::new(Scene::Cube);
    d.handle(mouse(Action::Down(Button::Left), 0, 0, 1));
    d.handle(mouse(Action::Down(Button::Right), 0, 0, 3));
    d.handle(mouse(Action::Up(Button::Right), 0, 0, 1));
    d.handle(mouse(Action::Move, 72, 0, 1));
    assert_eq!(d.yaw, ONE - ONE / 10, "the left drag carries on");
    // the wheel: away from the user (negative) is closer
    let mut d = Demo::new(Scene::Cube);
    d.handle(mouse(Action::Wheel(-1), 0, 0, 0));
    assert_eq!(d.dist, demo3d::START_DIST * 7 / 8);
    d.handle(mouse(Action::Wheel(2), 0, 0, 0));
    assert!(d.dist > demo3d::START_DIST, "two steps out from one in");
    d.handle(mouse(Action::Wheel(-100), 0, 0, 0));
    assert!(d.dist >= demo3d::MIN_DIST, "a big step is still within the limits");
}

fn status_row() {
    let mut d = Demo::new(Scene::Cube);
    d.set_view((640, 480));
    assert_eq!(d.status(25), "- fps  0 tris  flat  640x");
    assert_eq!(d.status(28), "- fps  0 tris  flat  640x480");
    d.fps = 52;
    d.shown_tris = 4;
    d.tris = 6;
    let at80 = d.status(80);
    assert_eq!(at80.len(), 80);
    assert!(at80.starts_with("52 fps  4 tris  flat  640x480"), "{at80}");
    assert!(at80.ends_with("arrows orbit  +/- zoom  S shade  W wire  Q close"), "the shorter keys at 80: {at80}");
    let wide = d.status(120);
    assert!(wide.ends_with("arrows orbit  +/- zoom  S shade  W wire  R half  Q close") && wide.len() == 120, "{wide}");
    assert_eq!(d.status(40), "52 fps  4 tris  flat  640x480", "no keys when narrow");
    // shorter lists lose the rarely used keys first, and the arrows last
    assert!(d.status(70).ends_with("arrows orbit  +/- zoom  Q close"), "{}", d.status(70));
    assert!(d.status(56).ends_with("arrows orbit  Q close"), "{}", d.status(56));
    assert!(d.status(45).ends_with("arrows orbit"), "{}", d.status(45));
    // switches show
    d.half = true;
    assert_eq!(d.render_size(), (320, 240));
    assert!(d.status(60).starts_with("52 fps  4 tris  flat  320x240  half resolution"));
    d.half = false;
    d.light_follows = false;
    d.wire = true;
    assert!(d.status(60).starts_with("52 fps  4 tris  wireframe  640x480  light fixed"));
    // a longer left side still keeps the arrows (80 columns)
    for set in [|d: &mut Demo| d.smooth = true, |d: &mut Demo| d.half = true, |d: &mut Demo| d.light_follows = false] {
        let mut e = Demo::new(Scene::Cube);
        e.set_view((640, 480));
        e.fps = 52;
        set(&mut e);
        assert!(e.status(80).contains("arrows orbit"), "{}", e.status(80));
    }
    d.light_follows = true;
    d.wire = false;
    d.smooth = true;
    // paused: the word replaces the rate, and the count is the last frame's
    d.spinning = false;
    assert_eq!(d.status(40), "paused  6 tris  smooth  640x480");
    d.spinning = true;
    // trouble replaces the numbers
    d.problem = Some("not enough memory for the picture");
    assert!(d.status(80).starts_with("not enough memory for the picture"));
    // an odd viewport rounds up when halved, and is never empty
    let mut d = Demo::new(Scene::Cube);
    d.set_view((641, 481));
    d.half = true;
    assert_eq!(d.render_size(), (321, 241));
    d.set_view((0, 0));
    assert_eq!(d.render_size(), (1, 1));
}

/// `frames` frames at a steady spacing, the first at `from_ms`.
fn run_frames(d: &mut Demo, from_ms: u64, spacing_ms: u64, frames: u64) {
    for n in 0..frames {
        d.note_frame(from_ms + n * spacing_ms, true);
    }
}

fn render_size_rule() {
    // a fast demo works out its rate and keeps full size
    let mut d = Demo::new(Scene::Cube);
    run_frames(&mut d, 0, 20, 80);
    assert!(d.fps >= 45 && d.fps <= 55, "{}", d.fps);
    assert!(!d.half);
    // 10 frames a second: one slow measuring time is not enough, two in a row halve the size
    let mut d = Demo::new(Scene::Cube);
    run_frames(&mut d, 0, 100, 6);
    assert_eq!(d.fps, 12);
    assert!(!d.half, "once is not enough");
    d.dirty = false;
    run_frames(&mut d, 600, 100, 6);
    assert!(d.half && d.dirty && !d.manual, "twice in a row halves it and asks for a new picture");
    // a fast time in between starts the count again
    let mut d = Demo::new(Scene::Cube);
    run_frames(&mut d, 0, 100, 6);
    run_frames(&mut d, 600, 20, 26);
    assert!(d.fps >= 45, "{}", d.fps);
    run_frames(&mut d, 2000, 100, 6);
    assert!(!d.half, "a fast time in between starts the count again");
    // the user's choice (R) is kept: no halving once the size was chosen by hand
    let mut d = Demo::new(Scene::Cube);
    d.handle(Key::Char(b'r'));
    d.handle(Key::Char(b'r'));
    assert!(!d.half && d.manual);
    run_frames(&mut d, 0, 200, 40);
    assert!(!d.half, "chosen by hand");
    // a window that does not have the keyboard draws less often on purpose: never halved for it
    let mut d = Demo::new(Scene::Cube);
    for n in 0..40 {
        d.note_frame(n * 100, false);
    }
    assert!(!d.half && d.fps == 0);
    // frames drawn while paused say nothing about the speed
    let mut d = Demo::new(Scene::Cube);
    d.handle(Key::Char(b' '));
    run_frames(&mut d, 0, 200, 40);
    assert!(!d.half && d.fps == 0);
}

fn pictures() {
    // the cube turned 45 degrees: the top and two sides show, each in one colour of its own
    // (flat shading), three different brightnesses, and the corners are the background
    let mut d = Demo::new(Scene::Cube);
    d.spin = ONE / 8;
    let (frame, tris) = drawn(&mut d, Scene::Cube, (160, 120));
    assert_eq!(tris, 6, "three faces of two triangles");
    let seen = colors_in(&frame);
    assert_eq!(seen.len(), 3, "{seen:x?}");
    let bright: BTreeSet<u32> = seen.iter().map(|&c| sum(c)).collect();
    assert_eq!(bright.len(), 3, "three brightnesses");
    for corner in [0, 159, 160 * 119, 160 * 120 - 1] {
        assert_eq!(frame.pixels()[corner], COLORS.bg);
    }
    assert_ne!(frame.pixels()[160 * 60 + 80], COLORS.bg, "the cube is in the middle");
    // the same state draws the same picture
    let (again, _) = drawn(&mut d, Scene::Cube, (160, 120));
    assert!(again.pixels() == frame.pixels(), "drawing is deterministic");
    // wireframe draws far fewer pixels than the faces, smooth shading more colours
    let solid = frame.pixels().iter().filter(|&&p| p != COLORS.bg).count();
    d.wire = true;
    let (wire, _) = drawn(&mut d, Scene::Cube, (160, 120));
    let lines = wire.pixels().iter().filter(|&&p| p != COLORS.bg).count();
    assert!(lines > 100 && lines < solid / 4, "{lines} wire pixels, {solid} solid");
    d.wire = false;
    // the scenes
    for (scene, most, shades) in [(Scene::Pyramid, 6, 2), (Scene::Torus, 600, 10), (Scene::Sphere, 484, 10), (Scene::Textured, 12, 3)] {
        let mut d = Demo::new(scene);
        d.spin = ONE / 7;
        let (frame, tris) = drawn(&mut d, scene, (160, 120));
        assert!(tris >= 2 && tris <= most as u32, "{scene:?}: {tris} triangles");
        assert!(colors_in(&frame).len() >= shades, "{scene:?}: lit in several shades");
        assert_eq!(frame.pixels()[0], COLORS.bg, "{scene:?}");
    }
    // smooth shading varies across a round shape: more shades than flat does
    let mut round = Demo::new(Scene::Torus);
    let (smooth, _) = drawn(&mut round, Scene::Torus, (160, 120));
    round.smooth = false;
    let (flat, _) = drawn(&mut round, Scene::Torus, (160, 120));
    assert!(colors_in(&smooth).len() > 20 && colors_in(&flat).len() > 3, "{} smooth shades, {} flat", colors_in(&smooth).len(), colors_in(&flat).len());
    // the checkerboard shows both of its colours (and lit in shades of each)
    let mut tex = Demo::new(Scene::Textured);
    tex.pitch = 0;
    tex.spin = ONE / 8;
    let (frame, _) = drawn(&mut tex, Scene::Textured, (160, 120));
    assert!(colors_in(&frame).len() >= 4, "{:x?}", colors_in(&frame));
    // the camera: further away is smaller, and zooming in fills more of the picture
    let mut near = Demo::new(Scene::Cube);
    near.dist = demo3d::MIN_DIST * 2;
    let mut far = Demo::new(Scene::Cube);
    far.dist = demo3d::START_DIST * 2;
    let covered = |d: &mut Demo| drawn(d, Scene::Cube, (160, 120)).0.pixels().iter().filter(|&&p| p != COLORS.bg).count();
    assert!(covered(&mut near) > 2 * covered(&mut far));
    // a picture of any size draws, even a pixel, and a huge dist or target stays in range
    for size in [(1, 1), (3, 200), (200, 3)] {
        let mut d = Demo::new(Scene::Sphere);
        drawn(&mut d, Scene::Sphere, size);
    }
    let mut d = Demo::new(Scene::Cube);
    d.dist = i32::MAX;
    d.target = gfx::Vec3::new(i32::MAX, i32::MIN, 0);
    drawn(&mut d, Scene::Cube, (40, 30));
    // the light follows the camera or stays: turning the camera moves the first only
    let mut a = Demo::new(Scene::Cube);
    let fixed = a.light();
    a.yaw = ONE / 4;
    assert_ne!(a.light().dir, fixed.dir);
    a.light_follows = false;
    assert_eq!(a.light().dir, fixed.dir);
}

fn the_command() {
    use crate::shell::{CmdError, Shell};
    let mut sh = Shell::new();
    let mut run = |line: &str| -> Result<String, String> {
        let mut out = String::new();
        match sh.execute(line, &mut out) {
            Ok(()) => Ok(out),
            Err(CmdError::Usage) => Err(String::from("usage")),
            Err(CmdError::Message(m)) => Err(m),
        }
    };
    // outside the windowed desktop `3d` says so, for every scene that is a scene
    assert_eq!(run("3d").unwrap_err(), "3d: needs the desktop");
    assert_eq!(run("3d torus").unwrap_err(), "3d: needs the desktop");
    assert_eq!(run("3d 5").unwrap_err(), "3d: needs the desktop");
    assert!(run("3d cone").unwrap_err().starts_with("3d: cone: not a scene"));
    assert_eq!(run("3d cube sphere").unwrap_err(), "usage: 3d [scene]");
    assert!(run("help 3d").expect("help 3d").contains("3d [scene]"));
    assert!(crate::desktop::launch::launch(crate::desktop::launch::Launch::Demo3d(Scene::Cube)).is_err());
}
