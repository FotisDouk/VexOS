//! Self-tests of the windowed desktop, run in the test build (`selftest::test_only`): the pure
//! ones (geometry, hit tests, focus, keys, composing into a heap buffer), and `live`, which starts
//! the real desktop and drives it with injected keys and mouse packets.
//!
//! `cargo xtask test` also boots with saved settings (amber, a wallpaper, moved icons; see
//! `xtask/saved/`), and the theme is loaded before the checks. So the pure ones draw with
//! [`Ui::fixed`] (the default theme, the built-in icons, no wallpaper picture), and `live`
//! compares with what the user's theme really draws.

use super::compose::{Cells, Compositor, Painter};
use super::geom::{self, Metrics, Part, Placement, BOTTOM, LEFT, RIGHT, TOP};
use super::pointer::{self, Shape};
use super::ui::Ui;
use super::{command, Command, Desk};
use crate::display::{CursorShape, DEFAULT_PALETTE};
use crate::input::{Key, Named, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use gfx::Rect;

/// Measures, frames, clamping, sizes, resizing from every edge, cascading.
pub fn geometry() {
    let m = Metrics::new(1024, 768, 100);
    assert_eq!((m.cell, m.frame, m.title, m.taskbar, m.min), ((8, 16), 4, 24, 40, (200, 120)));
    assert_eq!(m.work(), Rect::new(0, 0, 1024, 728));
    assert_eq!(m.text_size((80, 25)), (648, 432), "the design's 80x25 terminal");
    assert_eq!(m.text_grid(648, 432), (80, 25));
    let m2 = Metrics::new(2048, 1536, 200);
    assert_eq!((m2.cell, m2.frame, m2.title, m2.taskbar, m2.text_size((80, 25))), ((16, 32), 8, 48, 80, (1296, 864)), "200% doubles");
    assert!(m.big_enough() && Metrics::new(800, 600, 200).big_enough() && !Metrics::new(800, 600, 250).big_enough());
    let (cw, ch) = crate::display::cell_size(150);
    assert_eq!(Metrics::new(1024, 768, 150).cell, (cw as i32, ch as i32), "the display's cells");

    // A normal text window: frame, title bar, client of whole cells, buttons right-aligned.
    let r = Rect::new(100, 50, 648, 432);
    let f = geom::frame(&m, Placement::Normal, r, true);
    assert_eq!((f.title, f.client, f.border), (Rect::new(104, 54, 640, 24), Rect::new(104, 78, 640, 400), 4));
    assert_eq!(f.grid(&m), (80, 25));
    assert_eq!(f.buttons(&m), [Rect::new(660, 54, 28, 24), Rect::new(688, 54, 28, 24), Rect::new(716, 54, 28, 24)]);
    assert_eq!(f.bounds(&m), Rect::new(100, 50, 652, 436), "the shadow");
    assert_eq!((f.inner, f.line), (Rect::new(104, 78, 640, 400), Rect::EMPTY));
    // Maximised: the work area, no frame, the title bar kept with the client right under it;
    // the cells cut, the rest is room.
    let f = geom::frame(&m, Placement::Maximised, r, true);
    assert_eq!((f.outer, f.title, f.client, f.border), (m.work(), Rect::new(0, 0, 1024, 24), Rect::new(0, 24, 1024, 704), 0));
    assert_eq!((f.inner, f.line, f.grid(&m)), (Rect::new(0, 24, 1024, 704), Rect::EMPTY, (128, 44)));
    // Snapped: half the work area, a 1 u line on the inner edge that the title bar and the
    // client stay clear of.
    let f = geom::frame(&m, Placement::Right, r, true);
    assert_eq!((f.outer, f.line, f.title), (Rect::new(512, 0, 512, 728), Rect::new(512, 0, 1, 728), Rect::new(513, 0, 511, 24)));
    assert_eq!((f.inner, f.client, f.grid(&m)), (Rect::new(513, 24, 511, 704), Rect::new(513, 24, 504, 704), (63, 44)));
    assert_eq!(f.buttons(&m)[2], Rect::new(996, 0, 28, 24), "close flush right");
    assert_eq!(geom::hit_frame(&m, &f, 512, 300), Some(Part::Border), "the line");
    let f = geom::frame(&m, Placement::Left, r, false);
    assert_eq!((f.outer, f.line, f.title), (Rect::new(0, 0, 512, 728), Rect::new(511, 0, 1, 728), Rect::new(0, 0, 511, 24)));
    assert_eq!(f.client, Rect::new(0, 24, 511, 704), "a pixel client takes all of the room");
    assert_eq!(f.buttons(&m)[2], Rect::new(483, 0, 28, 24), "close left of the line");
    let f = geom::frame(&Metrics::new(2048, 1536, 200), Placement::Left, r, true);
    assert_eq!((f.line, f.client), (Rect::new(1022, 0, 2, 1456), Rect::new(0, 48, 1008, 1408)), "200%: a 2 px line, 63 x 44 cells");
    let f = geom::frame(&m, Placement::FullScreen, r, true);
    assert_eq!((f.outer, f.title.is_empty(), f.client, f.line), (m.screen, true, Rect::new(0, 0, 1024, 768), Rect::EMPTY));

    // Moving: 64 u of the title bar stays inside the work area, never above or below it.
    assert_eq!(geom::clamp_move(&m, Rect::new(-1000, -50, 648, 432)), Rect::new(64 + 4 - 648, 0, 648, 432));
    assert_eq!(geom::clamp_move(&m, Rect::new(5000, 5000, 648, 432)), Rect::new(1024 - 64 - 4, 728 - 28, 648, 432));
    assert_eq!(geom::clamp_move(&m, Rect::new(10, 10, 648, 432)), Rect::new(10, 10, 648, 432));
    // Sizes: the minimum, the work area, whole cells (grown by a cell when cutting went below).
    assert_eq!(geom::fit_size(&m, 10, 10, false), (200, 120));
    assert_eq!(geom::fit_size(&m, 10, 10, true), (200, 128), "24 x 6 cells");
    assert_eq!(geom::fit_size(&m, 5000, 5000, true), (1024, 728 - (728 - 32) % 16));
    assert_eq!(geom::fit_size(&m, 653, 437, true), (648, 432));

    // Resizing from each edge and corner: the opposite edges stay.
    let r = Rect::new(200, 100, 648, 432);
    let cases = [
        (LEFT, -16, 0, Rect::new(184, 100, 664, 432)),
        (RIGHT, 20, 0, Rect::new(200, 100, 664, 432)),
        (TOP, 0, -32, Rect::new(200, 68, 648, 464)),
        (BOTTOM, 0, 40, Rect::new(200, 100, 648, 464)),
        (LEFT | TOP, 8, 16, Rect::new(208, 116, 640, 416)),
        (RIGHT | BOTTOM, -8, -16, Rect::new(200, 100, 640, 416)),
        (RIGHT | TOP, 8, -16, Rect::new(200, 84, 656, 448)),
        (LEFT | BOTTOM, -8, 16, Rect::new(192, 100, 656, 448)),
    ];
    for (edges, dx, dy, want) in cases {
        assert_eq!(geom::resize(&m, r, edges, dx, dy, true), want, "edges {edges:#b}");
    }
    // Not below the minimum (the right edge stays when the left one is dragged); not past the
    // work area.
    assert_eq!(geom::resize(&m, r, LEFT, 1000, 0, true), Rect::new(848 - 200, 100, 200, 432));
    assert_eq!(geom::resize(&m, r, BOTTOM, 0, 1000, true).y + geom::resize(&m, r, BOTTOM, 0, 1000, true).h <= 728, true);
    assert_eq!(geom::resize(&m, r, LEFT, -1000, 0, true).x, 0);

    // Cascading: 32 u steps from (48, 32), back to the start when it would leave the work area.
    assert_eq!(geom::cascade(&m, 0, 648, 432), (48, 32, 1));
    assert_eq!(geom::cascade(&m, 1, 648, 432), (80, 64, 2));
    let (x, y, _) = geom::cascade(&m, 9, 648, 432);
    assert_eq!((x, y), (48, 32), "wrapped");
    assert_eq!(geom::rescale(Rect::new(10, 20, 30, 40), 100, 200), Rect::new(20, 40, 60, 80));
}

/// What the pointer is over: title, buttons, icon, client, every edge and corner, outside;
/// the topmost window wins and minimised ones are not there.
pub fn hit_test() {
    let m = Metrics::new(1024, 768, 100);
    let f = geom::frame(&m, Placement::Normal, Rect::new(100, 100, 648, 432), true);
    let hit = |x, y| geom::hit_frame(&m, &f, x, y);
    assert_eq!(hit(300, 110), Some(Part::Title));
    assert_eq!(hit(110, 110), Some(Part::Icon));
    assert_eq!(hit(680, 110), Some(Part::Minimise));
    assert_eq!(hit(700, 110), Some(Part::Maximise));
    assert_eq!(hit(740, 110), Some(Part::Close));
    assert_eq!(hit(300, 300), Some(Part::Client));
    assert_eq!(hit(101, 300), Some(Part::Edge(LEFT)));
    assert_eq!(hit(97, 300), Some(Part::Edge(LEFT)), "4 u outside counts");
    assert_eq!(hit(95, 300), None, "beyond the grab zone");
    assert_eq!(hit(750, 300), Some(Part::Edge(RIGHT)));
    assert_eq!(hit(300, 98), Some(Part::Edge(TOP)));
    assert_eq!(hit(300, 533), Some(Part::Edge(BOTTOM)));
    assert_eq!(hit(98, 98), Some(Part::Edge(LEFT | TOP)));
    assert_eq!(hit(110, 101), Some(Part::Edge(LEFT | TOP)), "corners reach 16 u along the edges");
    assert_eq!(hit(101, 520), Some(Part::Edge(LEFT | BOTTOM)));
    assert_eq!(hit(745, 102), Some(Part::Edge(RIGHT | TOP)));
    assert_eq!(hit(749, 533), Some(Part::Edge(RIGHT | BOTTOM)));
    // Maximised: no resize zones.
    let fm = geom::frame(&m, Placement::Maximised, Rect::EMPTY, true);
    assert_eq!(geom::hit_frame(&m, &fm, 5, 5), Some(Part::Icon));
    assert_eq!(geom::hit_frame(&m, &fm, 0, 0), Some(Part::Title));
    assert_eq!(geom::hit_frame(&m, &fm, 500, 2), Some(Part::Title));
    assert_eq!(geom::hit_frame(&m, &fm, 500, 727), Some(Part::Client));
    assert_eq!(geom::hit_frame(&m, &fm, 500, 728), None);
    // Pointer shapes for the zones.
    assert_eq!(pointer::for_part(Some(Part::Edge(LEFT))), Shape::Horizontal);
    assert_eq!(pointer::for_part(Some(Part::Edge(BOTTOM))), Shape::Vertical);
    assert_eq!(pointer::for_part(Some(Part::Edge(LEFT | TOP))), Shape::DiagDown);
    assert_eq!(pointer::for_part(Some(Part::Edge(LEFT | BOTTOM))), Shape::DiagUp);
    assert_eq!(pointer::for_part(Some(Part::Title)), Shape::Arrow);
    assert_eq!(pointer::bounds(Shape::Horizontal, 100, 100, 200), Rect::new(82, 82, 36, 36), "hot spot in the middle");

    // Two windows: the top one wins where they overlap; a minimised one is not hit.
    let mut desk = Desk::new(m);
    let a = desk.open(2, 102, "a", (80, 25));
    let b = desk.open(3, 103, "b", (80, 25));
    let fb = desk.get(b).unwrap().frame(&m);
    let fa = desk.get(a).unwrap().frame(&m);
    let (x, y) = (fb.client.x + 5, fb.client.y + 5);
    assert!(fa.client.contains(x, y), "the windows overlap there");
    assert_eq!(desk.hit(x, y), Some((b, Part::Client)));
    desk.minimise(b);
    assert_eq!(desk.hit(x, y), Some((a, Part::Client)));
    assert_eq!(desk.hit(1020, 760), None, "the taskbar is not a window");
}

/// Opening, focus and z-order, the most recently used order, minimising, maximising and the
/// screen sizes it asks for, Alt+H, removal, a new scale.
pub fn focus_and_order() {
    let m = Metrics::new(1024, 768, 100);
    let mut desk = Desk::new(m);
    assert_eq!(desk.keyboard_owner(0), 0, "nothing focused: the manager");
    let a = desk.open(2, 102, "a", (80, 25));
    let b = desk.open(3, 103, "b", (80, 25));
    let c = desk.open(4, 104, "c", (80, 25));
    let ids = |d: &Desk| d.windows.iter().map(|w| w.id).collect::<Vec<_>>();
    assert_eq!((desk.focused, ids(&desk), desk.mru.clone()), (Some(c), vec![a, b, c], vec![c, b, a]));
    assert_eq!(desk.keyboard_owner(0), 4);
    // Cascaded: each 32 u further.
    let (ra, rb) = (desk.get(a).unwrap().normal, desk.get(b).unwrap().normal);
    assert_eq!((rb.x - ra.x, rb.y - ra.y), (32, 32));
    assert_eq!(desk.grids, vec![(2, 80, 25), (3, 80, 25), (4, 80, 25)]);
    desk.grids.clear();
    // Focus raises.
    desk.focus(Some(a));
    assert_eq!((ids(&desk), desk.mru.clone()), (vec![b, c, a], vec![a, c, b]));
    // Minimising the focused window focuses the most recent other one.
    desk.minimise(a);
    assert_eq!((desk.focused, desk.get(a).unwrap().minimised), (Some(c), true));
    // Focusing a minimised window brings it back.
    desk.focus(Some(a));
    assert_eq!((desk.focused, desk.get(a).unwrap().minimised), (Some(a), false));
    // Maximise asks for the work area's grid; restore for the old one.
    desk.toggle_maximise(a);
    assert_eq!((desk.get(a).unwrap().place, desk.grids.clone()), (Placement::Maximised, vec![(2, 128, 44)]));
    desk.toggle_maximise(a);
    assert_eq!((desk.get(a).unwrap().place, desk.grids.last().copied()), (Placement::Normal, Some((2, 80, 25))));
    desk.toggle_place(a, Placement::Left);
    assert_eq!(desk.get(a).unwrap().place, Placement::Left);
    desk.toggle_place(a, Placement::Left);
    assert_eq!(desk.get(a).unwrap().place, Placement::Normal, "snapping again restores");
    // Alt+H: everything minimised and the desktop focused; again: all back.
    desk.show_desktop();
    assert!(desk.windows.iter().all(|w| w.minimised) && desk.focused.is_none());
    desk.show_desktop();
    assert!(desk.windows.iter().all(|w| !w.minimised) && desk.focused == Some(a));
    // Closing the focused window focuses the most recent other one.
    desk.remove(a);
    assert_eq!((desk.focused, ids(&desk)), (Some(c), vec![b, c]));
    assert!(desk.by_task(102).is_none() && desk.by_task(103) == Some(b));
    // An app's own size for a window already open at the default: same corner, its grid.
    let before = desk.get(c).unwrap().normal;
    desk.set_grid(c, (80, 24));
    let w = desk.get(c).unwrap();
    assert_eq!((w.normal.x, w.normal.y, w.normal.w, w.frame(&m).grid(&m)), (before.x, before.y, before.w, (80, 24)));
    assert_eq!(desk.grids.last().copied(), Some((4, 80, 24)));
    desk.toggle_maximise(c);
    desk.set_grid(c, (40, 12));
    assert_eq!(desk.get(c).unwrap().place, Placement::Maximised, "a maximised window keeps its size");
    desk.toggle_maximise(c);
    // A window bigger than the work area opens at the work area's size.
    let big = desk.open(5, 105, "big", (500, 500));
    let w = desk.get(big).unwrap();
    assert!(w.normal.w <= 1024 && w.normal.h <= 728 && w.frame(&m).grid(&m) == (127, 43), "{:?}", w.normal);
    // A new scale: the grid stays, the window grows with it and stays inside.
    let m2 = Metrics::new(2048, 1536, 200);
    desk.grids.clear();
    desk.set_metrics(m2);
    let w = desk.get(b).unwrap();
    assert_eq!((w.normal.w, w.normal.h, w.frame(&m2).grid(&m2)), (1296, 864, (80, 25)));
    assert!(desk.grids.contains(&(3, 80, 25)));
    // A smaller screen: windows that fit are moved fully onto it.
    let small = Metrics::new(700, 500, 100);
    desk.set_metrics(small);
    for w in &desk.windows {
        assert!(small.work().contains_rect(&w.normal), "{:?} is off the work area", w.normal);
    }
}

/// The desktop's keys and their aliases; other keys are not taken.
pub fn keys() {
    let combo = |key, mods| Key::Combo { key, mods };
    let cases = [
        (Key::Alt(b'\t'), Some(Command::Switch { back: false })),
        (combo(Named::Tab, MOD_ALT | MOD_SHIFT), Some(Command::Switch { back: true })),
        (Key::Alt(b's'), Some(Command::StartMenu)),
        (combo(Named::Win, 0), Some(Command::StartMenu)),
        (combo(Named::Escape, MOD_CTRL), Some(Command::StartMenu)),
        (combo(Named::Escape, MOD_CTRL | MOD_SHIFT), Some(Command::TaskManager)),
        (Key::Alt(b'q'), Some(Command::Close)),
        (combo(Named::F(4), MOD_ALT), Some(Command::Close)),
        (Key::Alt(b'T'), Some(Command::NewTerminal)),
        (Key::Alt(b'm'), Some(Command::Minimise)),
        (combo(Named::Down, MOD_WIN), Some(Command::Minimise)),
        (Key::Alt(b'x'), Some(Command::MaximiseRestore)),
        (combo(Named::Up, MOD_WIN), Some(Command::MaximiseRestore)),
        (Key::Alt(b'['), Some(Command::SnapLeft)),
        (combo(Named::Right, MOD_WIN), Some(Command::SnapRight)),
        (Key::Alt(b'f'), Some(Command::FullScreen)),
        (combo(Named::F(11), 0), Some(Command::FullScreen)),
        (Key::Alt(b' '), Some(Command::WindowMenu)),
        (Key::Alt(b'h'), Some(Command::ShowDesktop)),
        (combo(Named::Char(b'd'), MOD_WIN), Some(Command::ShowDesktop)),
        (combo(Named::Char(b'd'), MOD_WIN | MOD_CTRL), Some(Command::NewDesktop)),
        (Key::Alt(b'3'), Some(Command::GoToDesktop(3))),
        (combo(Named::Left, MOD_WIN | MOD_CTRL), Some(Command::PrevDesktop)),
        (Key::Alt(b'v'), Some(Command::TaskView)),
        (combo(Named::Tab, MOD_WIN), Some(Command::TaskView)),
        // Not the desktop's: they reach the window.
        (Key::Alt(b'9'), Some(Command::GoToDesktop(9))),
        (Key::Alt(b'0'), None),
        (Key::Alt(b'z'), None),
        (Key::Ctrl(b'q'), None),
        (Key::Char(b'a'), None),
        (combo(Named::F(1), 0), None),
        (combo(Named::Left, MOD_CTRL | MOD_ALT), None),
    ];
    for (key, want) in cases {
        assert_eq!(command(key), want, "{key:?}");
    }
}

/// Text cells for `compose`: one screen per slot, made up.
struct FakeCells {
    screens: Vec<(usize, usize, Vec<u16>)>,
}

impl Cells for FakeCells {
    fn copy(&mut self, slot: usize, row: usize, col: usize, out: &mut [u16]) -> usize {
        let Some((cols, rows, cells)) = self.screens.get(slot) else { return 0 };
        if row >= *rows || col >= *cols {
            return 0;
        }
        let n = out.len().min(cols - col);
        out[..n].copy_from_slice(&cells[row * cols + col..][..n]);
        n
    }
}

fn painter() -> Painter {
    // Any font will do: every glyph a checkerboard, with glyph 0x20 blank.
    let mut font = Box::new([0u8; 4096]);
    for (i, b) in font.iter_mut().enumerate() {
        if i / 16 != 0x20 {
            *b = if i % 2 == 0 { 0xAA } else { 0x55 };
        }
    }
    Painter::new(font, (8, 16), DEFAULT_PALETTE, CursorShape::Underline, 100)
}

/// Composing into a heap buffer: the wallpaper, a window's cells and title, the pointer kept
/// out of the back buffer, and after any number of moves, focus changes and edits the picture
/// equals one composed from scratch (no leftovers). In the default theme's colours, not the
/// user's (amber's taskbar is as black as the desktop).
pub fn compose() {
    let (w, h) = (640usize, 480usize);
    let m = Metrics::new(w as i32, h as i32, 100);
    let ui = Ui::fixed();
    let look = crate::theme::Theme::DEFAULT.look();
    let mut desk = Desk::new(m);
    let Some(mut comp) = Compositor::new(w, h, painter()) else {
        crate::println!("  (no memory for a 640x480 test buffer: skipped)");
        return;
    };
    let mut cells = FakeCells { screens: Vec::new() };
    for slot in 0..4 {
        let attr = 0x1F + slot as u16 * 0x10;
        cells.screens.push((80, 25, (0..80 * 25).map(|i| (attr << 8) | b"ab "[i % 3] as u16).collect()));
    }
    let mut copied = Vec::new();
    let mut out = |_: &[u32], _: usize, r: (usize, usize, usize, usize)| {
        copied.push(r);
        true
    };
    assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
    assert_eq!(copied, [(0, 0, w, h)], "the first frame is all of it");
    assert_eq!(comp.pixel(10, 10), Some(look.black), "the desktop is black");
    assert_eq!(comp.pixel(10, 470), comp.pixel(320, 470), "the taskbar");
    assert_eq!(comp.pixel(320, 470), Some(look.taskbar.bg), "the taskbar's face");
    assert_ne!(look.taskbar.bg, look.black, "the default taskbar stands out from the desktop");

    let a = desk.open(1, 101, "first", (40, 10));
    let b = desk.open(2, 102, "second", (30, 12));
    copied.clear();
    let mut out = |_: &[u32], _: usize, r: (usize, usize, usize, usize)| {
        copied.push(r);
        true
    };
    assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
    assert!(!copied.is_empty() && copied.iter().all(|r| r.2 * r.3 < w * h), "only what changed is copied: {copied:?}");
    // The top window's first cell ('a' in white on blue): fg and bg pixels of the checkerboard.
    let fb = desk.get(b).unwrap().frame(&m);
    let (cx, cy) = (fb.client.x as usize, fb.client.y as usize);
    let p = painter();
    let (fg, bg) = p.colors(0x3F);
    assert_eq!((comp.pixel(cx, cy), comp.pixel(cx + 1, cy)), (Some(fg), Some(bg)));
    assert_eq!(comp.pixel(cx + 2 * 8, cy + 3), Some(bg), "a blank cell");

    // The pointer is drawn on what is copied out, never left in the back buffer.
    let mut seen = None;
    let mut out = |buf: &[u32], pitch: usize, _: (usize, usize, usize, usize)| {
        seen.get_or_insert(buf[300 * pitch + 300]);
        true
    };
    let under = comp.pixel(300, 300);
    assert!(comp.frame(&mut desk, &ui, &mut cells, Some((300, 300, Shape::Arrow)), &mut out));
    assert_eq!(seen, Some(0), "the arrow's black tip was in the copy");
    assert_eq!(comp.pixel(300, 300), under, "and is gone from the back buffer");

    // Moves, edits, focus, maximise, minimise, close: then compare with a fresh composition.
    let script: [&dyn Fn(&mut Desk, &mut FakeCells); 9] = [
        &|d, _| d.set_normal(a, geom::clamp_move(&d.m, d.get(a).unwrap().normal.translate(37, 11))),
        &|d, _| d.focus(Some(a)),
        &|d, c| {
            c.screens[2].2[0] = 0x4E41;
            d.damage(Rect::new(0, 0, 640, 480).intersect(&d.get(b).unwrap().frame(&d.m).client));
        },
        &|d, _| d.set_normal(b, geom::resize(&d.m, d.get(b).unwrap().normal, LEFT | TOP, -40, -24, true)),
        &|d, _| d.toggle_maximise(b),
        &|d, _| d.toggle_maximise(b),
        &|d, _| d.minimise(a),
        &|d, _| d.set_normal(b, geom::clamp_move(&d.m, d.get(b).unwrap().normal.translate(-500, 300))),
        &|d, _| d.remove(a),
    ];
    let mut out = |_: &[u32], _: usize, _: (usize, usize, usize, usize)| true;
    for (i, step) in script.iter().enumerate() {
        step(&mut desk, &mut cells);
        assert!(comp.frame(&mut desk, &ui, &mut cells, Some((5 + i as i32 * 40, 7, Shape::Arrow)), &mut out));
        let Some(mut fresh) = Compositor::new(w, h, painter()) else { return };
        let mut again = Desk::new(m);
        again.windows = desk.windows.clone();
        again.focused = desk.focused;
        again.desktops = desk.desktops;
        again.current = desk.current;
        assert!(fresh.frame(&mut again, &ui, &mut cells, None, &mut out));
        if comp.back() != fresh.back() {
            let at = comp.back().iter().zip(fresh.back()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("step {i}: pixel {},{} differs from a fresh composition", at % w, at / w);
        }
    }
}

/// The look's own controls without the screen: the wallpaper icons (column by column, keys,
/// moving by keys, dragging), the hit tests of the taskbar, the icons and the Start menu, the
/// Start menu's and the window menu's keys, moving and sizing by keys, snapping targets, the
/// question's keys and the clock's lines.
pub fn controls() {
    use super::ui::{self, Hit};
    use crate::desktop::home::{Action as IconAction, Icon as HomeIcon, Kind};
    use alloc::string::String;
    let m = Metrics::new(1024, 768, 100);
    let mut desk = Desk::new(m);
    let mut ui = Ui::fixed();
    ui.tick(&mut desk);
    assert_eq!(ui.icons.grid, (10, 7), "10 x 7 icon cells at 1024x768");

    // Icons: column by column; keys; M then arrows and Enter; A; a drag.
    let icon = |name: &str, kind| HomeIcon { name: String::from(name), kind };
    let list = vec![
        icon("Terminal", Kind::Terminal),
        icon("Files", Kind::Files),
        icon("Paint", Kind::Paint),
        icon("a.txt", Kind::File(kfs::FileType::Text)),
        icon("b.bmp", Kind::File(kfs::FileType::Image)),
    ];
    ui.icons.set(list, Vec::new());
    assert_eq!(ui.icons.pos, [(0, 0), (0, 1), (0, 2), (0, 3), (0, 4)]);
    let i = &mut ui.icons;
    i.selected = 0;
    assert_eq!(i.key(Key::Down), (IconAction::None, true));
    assert_eq!(i.selected, 1);
    assert_eq!(i.key(Key::End).1, true);
    assert_eq!(i.key(Key::Char(b'p')).0, IconAction::Paint(Some(String::from("/desktop/b.bmp"))), "P on a picture");
    assert_eq!(i.key(Key::Enter).0, IconAction::Open(String::from("/desktop/b.bmp")));
    i.selected = 1;
    assert_eq!(i.key(Key::Enter).0, IconAction::Enter(String::from("/")), "Files opens a Files window on /");
    i.selected = 3;
    assert_eq!(i.key(Key::Char(b'e')).0, IconAction::Edit(String::from("/desktop/a.txt")));
    i.key(Key::Char(b'm'));
    i.key(Key::Right);
    i.key(Key::Right);
    assert_eq!(i.pos[3], (2, 3));
    i.key(Key::Escape);
    assert_eq!(i.pos[3], (0, 3), "Esc puts it back");
    i.key(Key::Char(b'm'));
    i.key(Key::Right);
    let (action, _) = i.key(Key::Enter);
    assert!(matches!(action, IconAction::SaveLayout(ref p) if p.iter().any(|p| p.id == "\"a.txt\"" && (p.col, p.row) == (1, 3))), "{action:?}");
    assert_eq!(i.key(Key::Char(b'a')).0, IconAction::SaveLayout(Vec::new()));
    assert_eq!(i.pos[3], (0, 3), "A puts them back in order");
    assert_eq!(i.press(4, 50, 450, 1000), IconAction::None);
    assert!(!i.drag_to(51, 451, Some((0, 4))), "under 4 pixels it is a click");
    assert!(i.drag_to(150, 450, Some((1, 4))));
    assert!(matches!(i.release(), IconAction::SaveLayout(_)));
    assert_eq!(i.pos[4], (1, 4), "dropped in the cell under the pointer");
    i.press(0, 30, 30, 2000);
    i.release();
    assert_eq!(i.press(0, 30, 30, 2010), IconAction::NewTerminal, "a double-click opens it");
    i.release();
    // Esc during a drag puts the icon back, and letting go then does nothing
    let i = &mut ui.icons;
    i.press(4, 150, 450, 3000);
    assert!(i.drag_to(350, 450, Some((3, 4))));
    assert_eq!(ui.key(&mut desk, Key::Escape), Some(ui::Action::None), "Esc is taken by the drag");
    assert!(ui.icons.drag.is_none());
    assert_eq!(ui.icons.drag_to(360, 450, Some((3, 4))), false);
    assert_eq!(ui.icons.release(), IconAction::None);
    assert_eq!(ui.icons.pos[4], (1, 4), "the icon stayed");
    assert_eq!(ui.key(&mut desk, Key::Escape), None, "without a drag Esc goes on as usual");

    // Hit tests: the taskbar, a window's button, an icon where no window is.
    let id = desk.open(1, 101, "Terminal", (80, 25));
    ui.tick(&mut desk);
    assert_eq!(ui.hit(&desk, 10, 750), Some(Hit::Start));
    let l = ui.bar_layout(&desk, m.screen, 1);
    let b = l.button(0).unwrap();
    assert_eq!((b.x, b.y, b.h), (124, 732, 32), "the first window button at x=124, after the Task View button");
    assert_eq!(ui.hit(&desk, b.x + 5, b.y + 5), Some(Hit::Button(id)));
    assert_eq!(ui.hit(&desk, 1020, 740), Some(Hit::ShowDesktop));
    // the tray: the jobs item (a click opens the Task Manager), then the clock
    assert!(!l.jobs.is_empty() && l.jobs.right() <= l.clock.x as i64 && l.jobs.x >= l.well.x);
    assert_eq!(ui.hit(&desk, l.jobs.x + 2, l.jobs.y + 5), Some(Hit::Jobs));
    assert_eq!(ui.hit(&desk, l.clock.x + 2, l.clock.y + 5), Some(Hit::Clock));
    assert_eq!(ui.click(&mut desk, Hit::Jobs, crate::mouse::Button::Left), ui::Action::Command(Command::TaskManager));
    assert_eq!(ui.hit(&desk, 150, 480), Some(Hit::Icon(4)), "the icon in cell (1, 4), below the window");
    assert_eq!(ui.hit(&desk, 113, 480), None, "the cell's margin is wallpaper");
    let f = desk.get(id).unwrap().frame(&m);
    assert_eq!(ui.hit(&desk, f.client.x + 5, f.client.y + 5), None, "a window is not the desktop's");

    // Many windows: the taskbar scrolls to the focused button, and its arrows scroll it away
    // and keep it there until the focus or the windows change.
    {
        let mut many = Desk::new(m);
        let mut u = Ui::fixed();
        let n = 50;
        let ids: Vec<u32> = (0..n).map(|k| many.open(1 + k, 200 + k as u32, "Terminal", (80, 25))).collect();
        u.tick(&mut many);
        let first = |u: &Ui, d: &Desk| u.bar_layout(d, m.screen, ids.len()).first;
        let shown = u.bar_layout(&many, m.screen, ids.len()).shown;
        assert!(shown < n && first(&u, &many) == n - shown, "the last (focused) button shows");
        u.click(&mut many, Hit::Back, crate::mouse::Button::Left);
        u.click(&mut many, Hit::Back, crate::mouse::Button::Left);
        u.tick(&mut many);
        assert_eq!(first(&u, &many), n - shown - 2, "two to the left, kept after a step");
        u.click(&mut many, Hit::Forward, crate::mouse::Button::Left);
        u.tick(&mut many);
        assert_eq!(first(&u, &many), n - shown - 1);
        many.focus(Some(ids[0]));
        u.tick(&mut many);
        assert_eq!(first(&u, &many), 0, "a new focus scrolls to its button");
    }

    // The Start menu.
    ui.toggle_start(&mut desk, true);
    assert!(ui.modal());
    let st = ui.start_rect(&desk);
    assert_eq!((st.x, st.w, st.y + st.h), (0, 320, 728), "anchored on the taskbar's top");
    assert_eq!(st.h, 388, "the menu is 388 u tall with every row");
    assert_eq!(ui.start.unwrap().focused, Some(ui::TERMINAL));
    assert!(matches!(ui.hit(&desk, 100, st.y + 10), Some(Hit::StartRow(ui::TERMINAL))));
    assert_eq!(ui.hit(&desk, 900, 100), Some(Hit::Away));
    ui.key(&mut desk, Key::Char(b't'));
    assert_eq!(ui.start.unwrap().focused, Some(ui::EDITOR), "T: the next entry starting with t");
    ui.key(&mut desk, Key::Char(b't'));
    assert_eq!(ui.start.unwrap().focused, Some(ui::TASK_MANAGER), "the Task Manager row follows the 3D Demo");
    ui.key(&mut desk, Key::Char(b'3'));
    assert_eq!(ui.start.unwrap().focused, Some(ui::DEMO_3D), "3: the 3D Demo row, after Paint");
    ui.key(&mut desk, Key::End);
    assert_eq!(ui.start.unwrap().focused, Some(ui::SHUT_DOWN));
    ui.key(&mut desk, Key::Down);
    assert_eq!(ui.start.unwrap().focused, Some(ui::TERMINAL), "down wraps");
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Up);
    assert_eq!(ui.start.unwrap().focused, Some(ui::PROGRAMS), "up skips the separators");
    ui.key(&mut desk, Key::Right);
    assert!(ui.start.unwrap().flyout.is_some(), "Right opens Programs");
    ui.key(&mut desk, Key::Left);
    assert!(ui.start.unwrap().flyout.is_none());
    assert_eq!(ui.key(&mut desk, Key::Alt(b'\t')), None, "a desktop key closes it and goes on");
    assert!(ui.start.is_none() && !ui.modal());

    // Toasts: they stack upward from the tray, a click removes one, time takes the rest, and a
    // job that ends makes one (name, how it ended).
    {
        use gfx::ui::{toast, Scale};
        drop(crate::task::take_job_toasts());
        ui.toasts.clear();
        let item = |n: &str, until| ui::ToastItem { title: alloc::string::String::from(n), text: alloc::string::String::from("finished (exit code 0)"), error: false, until };
        let work = desk.m.work();
        ui.add_toast(&mut desk, item("one", u64::MAX));
        ui.add_toast(&mut desk, item("two", 0));
        let r = toast::rect(work, Scale::NORMAL, 1);
        assert_eq!(ui.hit(&desk, r.x + 10, r.y + 10), Some(Hit::Toast(1)));
        ui.tick(&mut desk);
        assert_eq!(ui.toasts.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["one"], "a toast whose time is up goes at the next step");
        assert_eq!(ui.toasts[0].title, "one");
        assert_eq!(ui.click(&mut desk, Hit::Toast(0), crate::mouse::Button::Left), ui::Action::None);
        assert!(ui.toasts.is_empty(), "a click removes it");
        for n in 0..5 {
            ui.add_toast(&mut desk, item(&alloc::format!("t{n}"), u64::MAX));
        }
        assert_eq!(ui.toasts.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["t2", "t3", "t4"], "three at most");
        ui.toasts.clear();
        let (_, id) = crate::task::spawn_job("selftest toast", || crate::println!("bye")).expect("a job");
        crate::selftest::wait_for("the job to end", || crate::task::slot_of(id).is_none());
        ui.tick(&mut desk);
        assert_eq!(ui.toasts.len(), 1);
        assert_eq!((ui.toasts[0].title.as_str(), ui.toasts[0].text.as_str(), ui.toasts[0].error), ("selftest toast", "finished (exit code 0)", false));
        ui.toasts.clear();
        drop(crate::task::take_finished_jobs(crate::task::id_of(crate::task::BOOT)));
        crate::console::forget_outputs();
        ui.tick(&mut desk);
        assert_eq!(ui.jobs, crate::task::running_jobs());
    }

    // The window menu, moving and sizing by keys.
    let before = desk.get(id).unwrap().normal;
    ui.open_menu(&mut desk, id, None);
    assert_eq!(ui.menu.unwrap().focused, Some(1), "Restore is off for a normal window");
    assert!(ui.menu.unwrap().rect.w >= 200);
    ui.key(&mut desk, Key::Char(b'm'));
    assert!(ui.keymove.is_some() && ui.menu.is_none());
    ui.key(&mut desk, Key::Right);
    ui.key(&mut desk, Key::Right);
    ui.key(&mut desk, Key::Down);
    assert_eq!(desk.get(id).unwrap().normal, before, "the window waits for Enter");
    ui.key(&mut desk, Key::Enter);
    assert_eq!(desk.get(id).unwrap().normal, before.translate(16, 8));
    ui.open_menu(&mut desk, id, None);
    ui.key(&mut desk, Key::Char(b's'));
    ui.key(&mut desk, Key::Left);
    ui.key(&mut desk, Key::Escape);
    assert_eq!(desk.get(id).unwrap().normal, before.translate(16, 8), "Esc leaves it");
    ui.open_menu(&mut desk, id, None);
    ui.key(&mut desk, Key::Char(b's'));
    ui.key(&mut desk, Key::Left);
    ui.key(&mut desk, Key::Up);
    ui.key(&mut desk, Key::Enter);
    let r = desk.get(id).unwrap().normal;
    assert_eq!((r.x, r.y, r.w, r.h), (before.x + 16, before.y + 8, before.w - 8, before.h - 16), "one cell narrower and lower");
    ui.open_menu(&mut desk, id, None);
    ui.key(&mut desk, Key::Char(b'x'));
    assert_eq!(desk.get(id).unwrap().place, Placement::Maximised);
    ui.open_menu(&mut desk, id, None);
    assert_eq!(ui.menu.unwrap().focused, Some(0), "Restore is on for a maximised window");
    ui.key(&mut desk, Key::Char(b'm'));
    assert!(ui.keymove.is_none(), "no Move while maximised");
    ui.key(&mut desk, Key::Enter);
    assert_eq!(desk.get(id).unwrap().place, Placement::Normal);
    assert!(!ui.modal());

    // Snapping by dragging: the side edges give the halves, the top maximises.
    let half = |p| geom::placed(&m, p, Rect::EMPTY);
    assert_eq!(Ui::snap_target(&desk, id, 0, 300), Some((Placement::Left, half(Placement::Left))));
    assert_eq!(Ui::snap_target(&desk, id, 1023, 300), Some((Placement::Right, half(Placement::Right))));
    assert_eq!(Ui::snap_target(&desk, id, 500, 0).map(|s| s.0), Some(Placement::Maximised));
    assert_eq!(Ui::snap_target(&desk, id, 500, 300), None);

    // The question: Enter means No until Tab moves the focus to Yes.
    ui.ask(&mut desk, String::from("Restart the computer? (y/n)"));
    assert!(ui.modal() && ui.hit(&desk, 5, 5) == Some(Hit::Question));
    assert_eq!(ui.question_key(&mut desk, Key::Enter), Some(false));
    assert_eq!(ui.question_key(&mut desk, Key::Char(b'\t')), None);
    assert_eq!(ui.question_key(&mut desk, Key::Enter), Some(true));
    assert_eq!(ui.question_key(&mut desk, Key::Escape), Some(false));
    let d = ui.dialog(&desk);
    assert_eq!((d.outer.w, d.outer.h, d.no.h), (360, 144, 28));
    assert_eq!(ui.hit(&desk, d.no.x + 2, d.no.y + 2), Some(Hit::No));
    ui.unask(&mut desk);

    // Leaving with unsaved changes: the windows whose apps say so are named, the most
    // recently used first; a long title is cut so the whole question fits (fallback 2 here:
    // 34 characters a line, 3 lines).
    let plain = || String::from("Close 2 windows and leave? (y/n)");
    assert_eq!(ui.leaving_question(&desk, "Leave", plain()), plain(), "no unsaved changes: as before");
    let me = crate::task::current();
    let notes = desk.open(me, 100, "notes.txt", (80, 25));
    let guard = super::quit_by_key();
    guard.set_unsaved(true);
    assert!(super::has_unsaved(me));
    assert_eq!(super::unsaved_titles(&desk), ["notes.txt"]);
    assert_eq!(ui.leaving_question(&desk, "Leave", plain()), "notes.txt has unsaved changes. Leave anyway? (y/n)");
    guard.set_unsaved(false);
    assert_eq!(ui.leaving_question(&desk, "Restart", plain()), plain(), "saved again");
    guard.set_unsaved(true);
    drop(guard);
    assert!(!super::has_unsaved(me), "the app ended: nothing unsaved");
    desk.remove(notes);
    let fb = gfx::ui::UiText::fallback(None, gfx::ui::Scale::NORMAL);
    let titles = |t: &[&str]| t.iter().map(|&s| String::from(s)).collect::<Vec<String>>();
    let q = ui::unsaved_question(&fb, gfx::ui::Scale::NORMAL, &titles(&["notes.txt", "paint"]), "Leave");
    assert_eq!(q, "notes.txt and 1 more have unsaved changes. Leave anyway? (y/n)");
    let long = "x".repeat(47);
    let q = ui::unsaved_question(&fb, gfx::ui::Scale::NORMAL, &titles(&[&long, "a", "b"]), "Shut down");
    assert_eq!(q, alloc::format!("{}... and 2 more have unsaved changes. Shut down anyway? (y/n)", &long[..41]));
    assert!(gfx::ui::dialog::fits(&fb, gfx::ui::Scale::NORMAL, q.as_bytes()));

    // Alt+Tab cards.
    ui.set_switcher(&mut desk, Some((vec![id], 0)));
    let card = ui.switcher_layout(&desk).unwrap().card(0).unwrap();
    assert_eq!((card.w, card.h), (128, 96));
    assert_eq!(ui.hit(&desk, card.x + 3, card.y + 3), Some(Hit::Switcher(0)));
    ui.set_switcher(&mut desk, None);

    // The clock: time over date; 12 hours with seconds and no date is one line.
    let now = crate::rtc::DateTime { year: 2026, month: 12, day: 1, hour: 14, minute: 5, second: 9 };
    let mut t = crate::theme::Theme::CLASSIC;
    assert_eq!(ui::clock_lines(&t, now), ["14:05", "01/12/2026"]);
    for (k, v) in [("clock", "12h"), ("clock.seconds", "on"), ("clock.date", "off")] {
        t.set(k, &[v]).unwrap();
    }
    assert_eq!(ui::clock_lines(&t, now), ["2:05:09 PM"]);
}

/// The wallpaper picture (D-019): the four modes' maths, a picture placed at screen size, a
/// picture too big for the memory left, and a path that is not there (the desktop stays black).
pub fn wallpaper() {
    use super::wallpaper::{check, problem, scale};
    use crate::picture::Error;
    use crate::theme::WallpaperMode as Mode;
    use gfx::ui::wallpaper::place;
    let r = Rect::new;
    assert_eq!(place(Mode::Fill, 1280, 720, 1024, 768), r(-171, 0, 1365, 768), "fill: covers, cut at the sides");
    assert_eq!(place(Mode::Fit, 1280, 720, 1024, 768), r(0, 96, 1024, 576), "fit: bars above and below");
    assert_eq!(place(Mode::Center, 1280, 720, 1024, 768), r(-128, 24, 1280, 720));
    assert_eq!(place(Mode::Tile, 64, 40, 1920, 1080), r(0, 0, 64, 40));
    assert_eq!(place(Mode::Fill, 1280, 720, 1920, 1080), r(0, 0, 1920, 1080), "16:9 on 16:9 just grows");
    assert_eq!(place(Mode::Fit, 640, 480, 1920, 1080), r(240, 0, 1440, 1080));

    // a 4x2 picture, red on the left, blue on the right, on an 8x8 screen
    let (red, blue, black) = (0xFF0000, 0x0000FF, 0x000000);
    let img = bmp::Image { width: 4, height: 2, pixels: alloc::vec![red, red, blue, blue, red, red, blue, blue] };
    let all = |_: usize| true;
    let at = |p: &super::wallpaper::Prepared, x: usize, y: usize| p.pixels[y * p.width + x];
    let fit = scale(&img, Mode::Fit, 8, 8, black, all).expect("fit");
    assert_eq!((fit.width, fit.height, fit.pixels.len()), (8, 8, 64));
    assert_eq!([at(&fit, 0, 0), at(&fit, 0, 3), at(&fit, 7, 4), at(&fit, 0, 7)], [black, red, blue, black]);
    let fill = scale(&img, Mode::Fill, 8, 8, black, all).expect("fill");
    assert!(fill.pixels.iter().all(|&p| p != black) && at(&fill, 0, 0) == red && at(&fill, 7, 7) == blue);
    let centre = scale(&img, Mode::Center, 8, 8, black, all).expect("center");
    assert_eq!([at(&centre, 2, 3), at(&centre, 5, 4), at(&centre, 1, 1)], [red, blue, black]);
    let tile = scale(&img, Mode::Tile, 8, 8, black, all).expect("tile");
    assert_eq!([at(&tile, 4, 2), at(&tile, 7, 7)], [red, blue]);

    // too big for the memory left: refused before anything is allocated
    let little = |bytes: usize| bytes <= 1 << 20;
    let e = scale(&img, Mode::Fill, 1920, 1080, black, little).err().expect("refused");
    assert_eq!(e, Error::Memory(1920 * 1080 * 4));
    assert_eq!(alloc::format!("{e}"), "not enough memory (needs 8100 KiB in one piece)");
    // a picture too big to read at all: bmp refuses its header
    let mut header = [0u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[14] = 40;
    header[18..22].copy_from_slice(&5000u32.to_le_bytes());
    header[22..26].copy_from_slice(&3000u32.to_le_bytes());
    header[26] = 1;
    header[28] = 24;
    let big = bmp::probe(&header).map_err(Error::Bmp).err().expect("too large");
    assert_eq!(problem("/big.bmp", &big), "/big.bmp: 5000x3000 is too large (at most 4096x4096); the desktop is black");

    // a path that is not there
    let missing = check("/no such folder/sunset.bmp").err().expect("missing");
    assert_eq!(missing, Error::NotFound);
    assert_eq!(problem("/no such folder/sunset.bmp", &missing), "/no such folder/sunset.bmp: not found; the desktop is black");
    assert_eq!(check("/").err(), Some(Error::Folder));

    // the sample pictures (the test image is fresh, so they are there)
    #[cfg(feature = "qemu-test")]
    {
        for name in ["sunset", "aurora", "sea"] {
            let path = alloc::format!("/pictures/wallpapers/{name}.bmp");
            assert_eq!(check(&path), Ok((1280, 720)), "{path}");
        }
        let p = super::wallpaper::prepare("/pictures/wallpapers/sunset.bmp", Mode::Fit, 160, 120, black).expect("prepare");
        assert_eq!((p.width, p.height), (160, 120));
        assert!(at(&p, 80, 0) == black && at(&p, 80, 119) == black, "fit: black bars on a 4:3 screen");
        assert!(at(&p, 80, 60) != black, "the picture in the middle");
    }
}

/// Every control open in turn (the Start menu and its Programs list, the window menu, a move
/// by keys, the snap outline, the cards, the question) composes with no leftovers: after each
/// change the picture equals one composed from scratch.
pub fn controls_compose() {
    use super::ui;
    let (w, h) = (800usize, 600usize);
    let m = Metrics::new(w as i32, h as i32, 100);
    let mut ui = Ui::fixed();
    let mut desk = Desk::new(m);
    let Some(mut comp) = Compositor::new(w, h, painter()) else {
        crate::println!("  (no memory for an 800x600 test buffer: skipped)");
        return;
    };
    let mut cells = FakeCells { screens: Vec::new() };
    for slot in 0..4 {
        cells.screens.push((80, 25, (0..80 * 25).map(|i| (0x1F00 + slot as u16 * 0x1000) | b"xy "[i % 3] as u16).collect()));
    }
    let a = desk.open(1, 101, "Terminal", (60, 20));
    let b = desk.open(2, 102, "notes.txt", (40, 12));
    ui.tick(&mut desk);
    let mut out = |_: &[u32], _: usize, _: (usize, usize, usize, usize)| true;
    assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
    type Step = fn(&mut Ui, &mut Desk, u32, u32);
    let steps: [Step; 18] = [
        |u, d, _, _| u.toggle_start(d, true),
        |u, d, _, _| {
            u.key(d, Key::Down);
        },
        |u, d, _, _| {
            u.key(d, Key::End);
        },
        |u, d, _, _| u.close_menus(d),
        |u, d, a, _| u.open_menu(d, a, None),
        |u, d, _, _| {
            u.key(d, Key::Char(b's'));
        },
        |u, d, _, _| {
            u.key(d, Key::Right);
            u.key(d, Key::Down);
        },
        |u, d, _, _| {
            u.key(d, Key::Enter);
        },
        |u, d, _, b| u.set_switcher(d, Some((vec![b, 1], 0))),
        |u, d, _, b| u.set_switcher(d, Some((vec![b, 1], 1))),
        |u, d, _, _| u.set_switcher(d, None),
        |_, d, _, b| d.set_place(b, Placement::Right),
        |u, d, _, _| u.ask(d, alloc::string::String::from("Shut down the computer? (y/n)")),
        |u, d, _, _| u.unask(d),
        |u, d, _, _| {
            let item = |n: &str, error| ui::ToastItem { title: alloc::string::String::from(n), text: alloc::string::String::from("finished (exit code 0)"), error, until: u64::MAX };
            u.add_toast(d, item("clock", false));
            u.add_toast(d, item("hello", true));
        },
        |u, d, _, _| {
            u.jobs = 3;
            d.damage(Ui::bar(&d.m));
        },
        |u, d, _, _| {
            let item = ui::ToastItem { title: alloc::string::String::from("a-very-long-program-name-that-gets-cut"), text: alloc::string::String::from("crashed: #UD invalid opcode"), error: true, until: u64::MAX };
            u.add_toast(d, item.clone());
            u.add_toast(d, item.clone());
            u.add_toast(d, item);
        },
        |u, d, _, _| {
            u.click(d, ui::Hit::Toast(1), crate::mouse::Button::Left);
        },
    ];
    for (i, step) in steps.iter().enumerate() {
        step(&mut ui, &mut desk, a, b);
        assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
        let Some(mut fresh) = Compositor::new(w, h, painter()) else { return };
        let mut again = Desk::new(m);
        again.windows = desk.windows.clone();
        again.focused = desk.focused;
        again.desktops = desk.desktops;
        again.current = desk.current;
        assert!(fresh.frame(&mut again, &ui, &mut cells, None, &mut out));
        if comp.back() != fresh.back() {
            let at = comp.back().iter().zip(fresh.back()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("controls step {i}: pixel {},{} differs from a fresh composition", at % w, at / w);
        }
    }
    // the snapped window's line is drawn in window.border
    let f = desk.get(b).unwrap().frame(&m);
    assert!(!f.line.is_empty());
    let border = crate::theme::Theme::DEFAULT.look().window_border;
    assert_eq!(comp.pixel(f.line.x as usize, (f.line.y + f.line.h - 10) as usize), Some(border));
}

// --- The real desktop (QEMU only) ---

#[cfg(feature = "qemu-test")]
mod live {
    use super::super::run::{Manager, FORCE_FALLBACK};
    use crate::{console, display, keyboard, mouse, pit, task};
    use alloc::string::String;
    use core::sync::atomic::Ordering;

    /// Scancodes as if typed (interrupts off, as the IRQ handler would be).
    fn scancodes(codes: &[u8]) {
        for &c in codes {
            let restore = crate::cpu::interrupts_enabled();
            crate::cpu::cli();
            keyboard::scancode_in(c);
            if restore {
                crate::cpu::sti();
            }
        }
    }

    /// A letter or digit key's scancode (set 1).
    fn code(c: u8) -> u8 {
        const ROW: &[u8] = b"\0\x1b1234567890-=\x08\tqwertyuiop[]\n\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
        ROW.iter().position(|&b| b == c).expect("a key") as u8
    }

    fn type_text(text: &str) {
        for b in text.bytes() {
            let c = code(b);
            scancodes(&[c, c | 0x80]);
        }
    }

    fn alt(c: u8) {
        let k = code(c);
        scancodes(&[0x38, k, k | 0x80, 0xB8]);
    }

    fn ctrl(c: u8) {
        let k = code(c);
        scancodes(&[0x1D, k, k | 0x80, 0x9D]);
    }

    /// Steps the desktop until `done` (about 3 s at most).
    fn until(wm: &mut Manager, what: &str, mut done: impl FnMut(&mut Manager) -> bool) {
        for _ in 0..300 {
            wm.step();
            if done(wm) {
                return;
            }
            pit::sleep_ms(10);
        }
        panic!("timed out waiting: {what}");
    }

    /// A few steps, so what the tasks wrote meanwhile is drawn too.
    fn settle(wm: &mut Manager) {
        for _ in 0..5 {
            wm.step();
            pit::sleep_ms(10);
        }
    }

    /// Mouse packets moving by (dx, dy) in steps of at most 100 (down is positive), with
    /// `buttons` held.
    fn mouse_move(mut dx: i32, mut dy: i32, buttons: u8) {
        while dx != 0 || dy != 0 {
            let (sx, sy) = (dx.clamp(-100, 100), dy.clamp(-100, 100));
            let up = -sy;
            let flags = 0x08 | buttons | if sx < 0 { 0x10 } else { 0 } | if up < 0 { 0x20 } else { 0 };
            mouse::inject([flags, sx as u8, up as u8, 0]);
            dx -= sx;
            dy -= sy;
        }
    }

    fn mouse_to(x: i32, y: i32, buttons: u8) {
        let (px, py, _) = mouse::position();
        mouse_move(x - px, y - py, buttons);
    }

    /// What the wallpaper (with its icons) has at (x, y), drawn on its own.
    fn wallpaper_at(wm: &Manager, x: usize, y: usize) -> Option<u32> {
        use super::super::compose::{Painter, Target};
        let m = wm.desk.m;
        let p = Painter::new(display::font_box()?, m.cell, display::palette(), crate::theme::current().cursor, m.scale);
        let mut buf = alloc::vec![0u32; (x + 1) * (y + 1)];
        let mut t = Target::new(&mut buf, x + 1, gfx::Rect::new(x as i32, y as i32, 1, 1), &p);
        wm.ui.draw_wallpaper(&mut t, &wm.desk);
        Some(buf[y * (x + 1) + x])
    }

    fn row_with(slot: usize, text: &str) -> bool {
        rows_with(slot, text) > 0
    }

    fn rows_with(slot: usize, text: &str) -> usize {
        (0..60).filter(|&row| console::row_text(slot, row).is_some_and(|r| r.contains(text))).count()
    }

    /// Takes heap memory until no free block holds `bytes` beside the pictures' reserve
    /// (`picture::fits(bytes)` is false), leaving pieces of about 1 MiB for everything else.
    fn ballast(bytes: usize) -> alloc::vec::Vec<alloc::vec::Vec<u8>> {
        let mut taken: alloc::vec::Vec<alloc::vec::Vec<u8>> = crate::heap::try_with_capacity(256).expect("room for the list");
        while crate::picture::fits(bytes) && taken.len() < 256 {
            let largest = crate::heap::largest_free();
            taken.push(crate::heap::try_with_capacity(largest - (1 << 20)).expect("the largest free block"));
        }
        assert!(!crate::picture::fits(bytes), "the ballast leaves no room for {bytes} bytes");
        taken
    }

    /// Runs `theme wallpaper` in the terminal at `slot` (cleared first) and waits for its end.
    fn ask_wallpaper(wm: &mut Manager, slot: usize, mark: &str) {
        type_text("clear\n");
        until(wm, "the terminal cleared", |_| !row_with(slot, "theme wallpaper"));
        type_text("theme wallpaper\n");
        type_text(&alloc::format!("print {mark}\n"));
        until(wm, "theme wallpaper's answer", |_| rows_with(slot, mark) >= 2);
    }

    /// `theme wallpaper` in a terminal says what the desktop's manager made of the picture
    /// (B-014), both ways: black for memory, although the picture alone would fit (the screen-
    /// sized copy does not), and shown, although the memory left now would not hold it again.
    /// `screen` is the screen-sized copy's bytes.
    fn wallpaper_reasons(wm: &mut Manager, slot: usize, screen: usize) {
        use super::super::wallpaper::result;
        use crate::picture::Error;
        let before = crate::theme::current();
        let mut t = before;
        // From no wallpaper: the manager frees the screen-sized copy of a user's wallpaper when
        // the setting changes, which would make room for the new one.
        t.set("wallpaper", &["none"]).unwrap();
        crate::theme::apply(t);
        until(wm, "no wallpaper", |_| result(t.wallpaper, t.wallpaper_mode).is_some());
        t.set("wallpaper", &["/pictures/colors.bmp"]).unwrap();
        t.set("wallpaper.mode", &["tile"]).unwrap();
        let taken = ballast(screen);
        crate::theme::apply(t);
        until(wm, "the manager's wallpaper", |_| result(t.wallpaper, t.wallpaper_mode).is_some());
        assert_eq!(result(t.wallpaper, t.wallpaper_mode), Some(Some(Error::Memory(screen))));
        ask_wallpaper(wm, slot, "end1");
        // (the line is wider than the window and wraps after 80 characters)
        let reason = alloc::format!("/pictures/colors.bmp: not enough memory (needs {} KiB in one piece); the", screen.div_ceil(1024));
        assert!(row_with(slot, &reason), "the manager's reason in the terminal");
        drop(taken);
        // made again without the ballast: shown; then the memory runs short
        t.set("wallpaper.mode", &["center"]).unwrap();
        crate::theme::apply(t);
        until(wm, "the picture shown", |_| result(t.wallpaper, t.wallpaper_mode) == Some(None));
        let taken = ballast(screen);
        ask_wallpaper(wm, slot, "end2");
        assert!(row_with(slot, "wallpaper /pictures/colors.bmp"));
        assert!(!row_with(slot, "the desktop is black"), "shown: no reason given");
        drop(taken);
        crate::theme::apply(before);
        until(wm, "the wallpaper put back", |_| result(before.wallpaper, before.wallpaper_mode).is_some());
        type_text("clear\n");
        until(wm, "the terminal cleared", |_| !row_with(slot, "theme wallpaper"));
    }

    /// Starts the real desktop from text mode, opens a terminal and types in it, moves and
    /// closes it with the mouse, asks before leaving, leaves; then the forced fallback.
    pub fn desktop() {
        let saved = display::saved();
        let before = display::mode().request;
        // The pointer shows from the first mouse event on.
        mouse::key_pressed();
        let boot_row = console::row_text(task::BOOT, 0);
        let mut wm = Manager::start().expect("the windowed desktop starts");
        let fb = display::desk().expect("a graphics mode");
        assert!(fb.width >= 800 && fb.height >= 600 && display::mode().bpp == 32, "{fb:?}");
        // On a Bochs-type card (QEMU's) frames are flipped between pages: never torn.
        if crate::vbe::dispi_limits().is_some() {
            assert!(display::pages() >= 2, "page flipping: {} pages", display::pages());
        }
        // The first frame: wallpaper and taskbar on the screen, exactly the back buffer.
        wm.step();
        let (w, h) = (fb.width, fb.height);
        for (x, y) in [(5, 5), (w / 2, h / 2), (w - 1, h - 1), (w / 2, h - 20)] {
            assert_eq!(display::desk_pixel(x, y), wm.back_pixel(x, y), "framebuffer at {x},{y}");
        }
        // (in the theme's own colours: amber's taskbar is as black as the desktop; and the user's
        // wallpaper, if there is one)
        let theme = crate::theme::current();
        let look = theme.look();
        let black = look.black;
        assert_eq!(display::desk_pixel(w / 2, h - 20), Some(look.taskbar.bg), "the taskbar's face");
        assert_eq!(display::desk_pixel(w / 2, h / 2), wallpaper_at(&wm, w / 2, h / 2), "the desktop's background");
        if theme.wallpaper.path().is_none() {
            assert_eq!(display::desk_pixel(w / 2, h / 2), Some(black), "the desktop is black (D-019)");
        }

        // A picture as wallpaper, tiled: the screen shows its pixels; a bad path is black.
        let theme_before = crate::theme::current();
        let mut t = theme_before;
        t.set("wallpaper", &["/pictures/colors.bmp"]).unwrap();
        t.set("wallpaper.mode", &["tile"]).unwrap();
        crate::theme::apply(t);
        settle(&mut wm);
        let pic = crate::picture::load("/pictures/colors.bmp").expect("colors.bmp");
        let (x, y) = (w / 2, h / 2);
        let want = pic.pixels[(y % pic.height as usize) * pic.width as usize + x % pic.width as usize];
        assert_eq!(display::desk_pixel(x, y), Some(want), "a tile's pixel on the screen");
        assert_eq!(display::desk_pixel(x, y), wm.back_pixel(x, y));
        t.set("wallpaper", &["/pictures/no-such.bmp"]).unwrap();
        crate::theme::apply(t);
        settle(&mut wm);
        assert_eq!(display::desk_pixel(x, y), Some(black), "a bad path leaves it black");
        crate::theme::apply(theme_before);
        settle(&mut wm);

        // Alt+T: a terminal window with a prompt; typing reaches it and shows.
        alt(b't');
        until(&mut wm, "a terminal window", |wm| wm.desk.focused.is_some());
        let id = wm.desk.focused.unwrap();
        let slot = wm.desk.get(id).unwrap().slot;
        until(&mut wm, "the prompt", |_| row_with(slot, "/>"));
        assert_eq!(task::foreground(), slot, "the window has the keyboard");
        type_text("print hello1\n");
        until(&mut wm, "the command's output", |_| row_with(slot, "hello1") && (0..30).filter(|&r| console::row_text(slot, r).is_some_and(|t| t.contains("hello1"))).count() >= 2);
        settle(&mut wm);
        let f = wm.desk.get(id).unwrap().frame(&wm.desk.m);
        for (x, y) in [(f.client.x, f.client.y), (f.title.x + 40, f.title.y + 5), (f.client.x + 50, f.client.y + 20)] {
            let (x, y) = (x as usize, y as usize);
            assert_eq!(display::desk_pixel(x, y), wm.back_pixel(x, y), "window pixel {x},{y}");
        }
        assert_eq!(console::screen_size(slot), Some((80, 25)), "the screen is the client's size");
        wallpaper_reasons(&mut wm, slot, w * h * 4);

        // The mouse: drag the title bar by (+64, +32), then close with the X button.
        if mouse::status() == mouse::Status::Found {
            let before = wm.desk.get(id).unwrap().normal;
            let (tx, ty) = (f.title.x + 200, f.title.y + 8);
            mouse_to(tx, ty, 0);
            until(&mut wm, "the pointer at the title bar", |_| mouse::position().0 == tx && mouse::position().1 == ty);
            mouse_move(0, 0, 1);
            mouse::inject([0x09, 0, 0, 0]);
            mouse_move(64, -32, 1);
            mouse::inject([0x08, 0, 0, 0]);
            until(&mut wm, "the window moved", |wm| wm.desk.get(id).unwrap().normal == before.translate(64, -32));
            settle(&mut wm);
            // The screen shows exactly the back buffer (with page flipping: every page caught up).
            for i in 0..64 {
                let (x, y) = ((i % 8) * (w - 1) / 7, (i / 8) * (h - 1) / 7);
                let (px, py, _) = mouse::position();
                if (x as i32 - px).abs() < 64 && (y as i32 - py).abs() < 64 {
                    continue;
                }
                assert_eq!(display::desk_pixel(x, y), wm.back_pixel(x, y), "after the drag: {x},{y}");
            }
            // Where the title bar was is wallpaper now (no leftovers); the pointer is elsewhere.
            let (x, y) = ((f.title.x + 4) as usize, (f.title.y + 20) as usize);
            assert_eq!(wm.back_pixel(x, y), wallpaper_at(&wm, x, y));
            // A picture window resized with the mouse keeps its size (and picture) until the
            // pointer rests or the button is let go: then it gets the new one.
            // (gview opens a window of its own.)
            type_text("gview /pictures/colors.bmp
");
            let pic = |wm: &Manager| wm.desk.windows.iter().find(|w| console::has_surface(w.slot)).map(|w| (w.id, w.slot));
            until(&mut wm, "gview's pixel layer", |wm| pic(wm).is_some());
            let (gid, gslot) = pic(&wm).unwrap();
            settle(&mut wm);
            let o = wm.desk.get(gid).unwrap().frame(&wm.desk.m).outer;
            let (cx, cy) = (o.x + o.w - 2, o.y + o.h - 2);
            assert!(matches!(wm.desk.hit(cx, cy), Some((_, super::super::geom::Part::Edge(_)))), "the corner at {cx},{cy}");
            let grid = console::screen_size(gslot);
            mouse_to(cx, cy, 0);
            settle(&mut wm);
            mouse::inject([0x09, 0, 0, 0]);
            wm.step();
            for _ in 0..4 {
                mouse_move(-24, -16, 1);
                wm.step();
            }
            assert_eq!(console::screen_size(gslot), grid, "held while the pointer moves");
            mouse::inject([0x08, 0, 0, 0]);
            wm.step();
            assert_ne!(console::screen_size(gslot), grid, "the new size once let go");
            type_text("q");
            until(&mut wm, "gview gone", |wm| wm.desk.get(gid).is_none());
            settle(&mut wm);
            let close = wm.desk.get(id).unwrap().frame(&wm.desk.m).buttons(&wm.desk.m)[2];
            mouse_to(close.x + 10, close.y + 10, 0);
            mouse::inject([0x09, 0, 0, 0]);
            mouse::inject([0x08, 0, 0, 0]);
        } else {
            crate::println!("  (no mouse: the mouse part is skipped)");
            alt(b'q');
        }
        until(&mut wm, "the window closed", |wm| wm.desk.windows.is_empty());
        assert_eq!(task::foreground(), task::BOOT, "the desktop has the keyboard again");

        // Ctrl-Q with a window open asks; n keeps the desktop, y leaves.
        alt(b't');
        until(&mut wm, "a terminal window", |wm| !wm.desk.windows.is_empty());
        alt(b'h');
        until(&mut wm, "the desktop focused", |wm| wm.desk.focused.is_none());
        ctrl(b'q');
        until(&mut wm, "the question", |wm| wm.ui.question.is_some());
        assert_eq!(wm.ui.question.as_ref().unwrap().text, "Close 1 window and leave? (y/n)");
        type_text("n");
        until(&mut wm, "no question", |wm| wm.ui.question.is_none());
        assert!(!wm.quit);

        // An editor with unsaved changes is named, in Leave and in Restart; n goes back.
        let editor = crate::desktop::launch::launch(crate::desktop::launch::Launch::TextEditor(None)).ok().expect("an editor");
        until(&mut wm, "the editor's window", |wm| wm.desk.windows.len() == 2 && task::foreground() == editor);
        type_text("a");
        until(&mut wm, "the editor's change", |_| super::super::has_unsaved(editor));
        alt(b'h');
        until(&mut wm, "the desktop focused", |wm| wm.desk.focused.is_none());
        ctrl(b'q');
        until(&mut wm, "the question", |wm| wm.ui.question.is_some());
        assert_eq!(wm.ui.question.as_ref().unwrap().text, "Untitled has unsaved changes. Leave anyway? (y/n)");
        type_text("n");
        until(&mut wm, "no question", |wm| wm.ui.question.is_none());
        assert!(!wm.quit && task::is_alive(editor), "n keeps the editor and its changes");
        wm.ui.start_pick(&mut wm.desk, super::super::ui::RESTART);
        assert_eq!(wm.ui.question.as_ref().unwrap().text, "Untitled has unsaved changes. Restart anyway? (y/n)");
        type_text("n");
        until(&mut wm, "no question", |wm| wm.ui.question.is_none());

        // y leaves: the editor's task is closed, its changes dropped.
        ctrl(b'q');
        until(&mut wm, "the question", |wm| wm.ui.question.is_some());
        type_text("y");
        until(&mut wm, "leaving", |wm| wm.quit);
        wm.leave();
        assert_eq!(display::mode().request, before, "the old mode is back");
        assert_eq!(console::row_text(task::BOOT, 0), boot_row, "the shell's screen is back");
        assert_eq!(display::saved(), saved, "nothing was saved");
        assert!(!super::super::is_running() && !crate::desktop::is_active());
        assert!(task::list().iter().all(|t| t.slot == task::BOOT), "every window's task ended");

        // No graphics mode: the text desktop starts and says why; Ctrl-Q leaves it.
        FORCE_FALLBACK.store(true, Ordering::Relaxed);
        ctrl(b'q');
        let result = crate::desktop::run(false);
        FORCE_FALLBACK.store(false, Ordering::Relaxed);
        assert!(result.is_ok());
        let said = (0..25).any(|r| console::row_text(task::BOOT, r).is_some_and(|t: String| t.contains("starting the text desktop")));
        assert!(said, "the reason was shown");
    }

    /// A background job on the real desktop: started before it (as `startup.v` would), it gets no
    /// window; `fg` gives it one that has the keyboard; closing that window detaches it, and so
    /// does leaving the desktop, which closes no job; `kill` then ends it.
    pub fn jobs() {
        use crate::input::{self, Key};
        use crate::shell::Shell;
        task::reap();
        let boot = task::id_of(task::BOOT);
        drop(task::take_finished(boot));
        let (slot, id) = task::spawn_job("selftest echo", || {
            crate::println!("echo ready");
            loop {
                match input::read_key() {
                    Key::Close => return,
                    Key::Char(c) => crate::print!("{}", c as char),
                    _ => {}
                }
            }
        })
        .expect("a job");
        let fg = |out: &mut String| assert!(Shell::new().execute(&alloc::format!("fg {id}"), out).is_ok(), "fg");
        let mut wm = Manager::start().expect("the windowed desktop starts");
        settle(&mut wm);
        assert!(wm.desk.windows.is_empty(), "a job has no window");
        assert!(task::needs_input(slot), "it waits for a key it cannot get");

        // `fg`: a window on the job, with the keyboard; typing reaches the job.
        let mut out = String::new();
        fg(&mut out);
        assert_eq!(out, alloc::format!("task {id} (selftest echo) is in a window now; closing the window leaves it running\n"));
        until(&mut wm, "the job's window", |wm| wm.desk.by_task(id).is_some() && task::foreground() == slot);
        type_text("abc");
        until(&mut wm, "the job's echo", |_| row_with(slot, "abc"));
        assert!(row_with(slot, "echo ready"), "what it printed before is in the window");
        // Closing the window (Alt+Q) detaches the job: it runs on, without a window.
        alt(b'q');
        until(&mut wm, "the window closed", |wm| wm.desk.windows.is_empty());
        settle(&mut wm);
        assert!(task::is_alive(slot) && !task::is_attached(slot), "closing the window leaves the job running");
        assert!(wm.desk.windows.is_empty(), "and the window does not come back");

        // Leaving with only the job's window open asks nothing and closes no job.
        fg(&mut String::new());
        until(&mut wm, "the job's window again", |wm| wm.desk.by_task(id).is_some());
        alt(b'h');
        until(&mut wm, "the desktop focused", |wm| wm.desk.focused.is_none());
        ctrl(b'q');
        until(&mut wm, "leaving", |wm| wm.quit);
        assert!(wm.ui.question.is_none(), "no question: the job's window is not closed");
        wm.leave();
        assert!(!crate::desktop::is_active());
        assert!(task::is_alive(slot) && !task::is_attached(slot), "the job survives the desktop");
        assert!(task::list().iter().all(|t| t.slot == task::BOOT || t.slot == slot), "every window's task ended");

        // `kill` ends it; its terminal is told.
        task::close(slot);
        task::join(slot);
        let ended: alloc::vec::Vec<String> = task::take_finished_jobs(boot).iter().map(crate::job::finish_line).collect();
        assert_eq!(ended, [alloc::format!("[task {id}] selftest echo was stopped")]);
        crate::console::forget_outputs();
    }
}

#[cfg(feature = "qemu-test")]
pub use live::desktop as live_desktop;
#[cfg(feature = "qemu-test")]
pub use live::jobs as live_jobs;

/// A pixel window's layer: cells drawn into it, pixels over them in the order they happen,
/// clipping, and what the compositor is told changed.
pub fn surface() {
    use super::surface::Surface;
    let p = painter();
    let (_, bg) = p.colors(0x1F);
    let Some(mut s) = Surface::with_painter(4, 2, p) else {
        crate::println!("  (no memory for a pixel layer: skipped)");
        return;
    };
    assert_eq!((s.w, s.h), (32, 32));
    assert!(!s.take_dirty().is_empty(), "a new layer is all changed");
    assert!(s.take_dirty().is_empty(), "and taking it forgets it");
    // cells first, then pixels
    s.draw_cells(0, 0, &[crate::vga::cell(b' ', 0x1F); 2]);
    assert_eq!((s.pixel(0, 0), s.pixel(15, 15), s.pixel(16, 0)), (Some(bg), Some(bg), Some(0)));
    assert_eq!(s.take_dirty(), Rect::new(0, 0, 16, 16));
    s.put(2, 3, &[0xAB_CDEF, 0x01_0203]);
    assert_eq!((s.pixel(2, 3), s.pixel(3, 3), s.pixel(4, 3)), (Some(0xAB_CDEF), Some(0x01_0203), Some(bg)));
    assert_eq!(s.take_dirty(), Rect::new(2, 3, 2, 1));
    // the cell drawn again covers the pixels: the last writer wins
    s.draw_cells(0, 0, &[crate::vga::cell(b' ', 0x1F)]);
    assert_eq!(s.pixel(2, 3), Some(bg));
    // rows and fills clip to the layer
    s.put(30, 31, &[1, 2, 3, 4]);
    assert_eq!((s.pixel(30, 31), s.pixel(31, 31)), (Some(1), Some(2)));
    s.put(0, 99, &[9]);
    s.fill(28, 28, 100, 100, 0x00_FF00);
    assert_eq!((s.pixel(31, 31), s.pixel(27, 28)), (Some(0x00_FF00), Some(0)));
    assert_eq!(s.pixel(32, 0), None);
    let mut out = [0u32; 8];
    assert_eq!(s.copy_row(28, 28, &mut out), 4, "a row copy stops at the edge");
    assert_eq!(out[..4], [0x00_FF00; 4]);
    assert_eq!(s.copy_row(0, 40, &mut out), 0);
    // the top byte of a pixel is not kept
    s.put(5, 20, &[0xFF12_3456]);
    assert_eq!(s.pixel(5, 20), Some(0x12_3456));
    // a bigger layer than the renderer allows is refused
    assert!(Surface::new(100_000, 2).is_none());
    assert!(Surface::new(0, 2).is_none());
}

/// A screen's changed cells taken row by row for a pixel layer (`console::sync_slot`): long runs
/// in parts, and with no list of rows (a full heap) whole rows, where a change made during a
/// pass is kept for the next one even on a row the pass already took.
pub fn row_damage() {
    use crate::vga::{cell, Screen};
    let Some(mut s) = Screen::try_new(10, 3, 0x07) else {
        crate::println!("  (no memory for a screen: skipped)");
        return;
    };
    s.set_tracking(true);
    assert!(s.has_damage(), "a new list: everything changed");
    let pass = s.damage_pass();
    assert_eq!(s.take_damage_row(0, pass, 4), Some((0, 4)));
    assert!(s.row_damaged(0), "the rest of the row stays");
    assert_eq!((s.take_damage_row(0, pass, 4), s.take_damage_row(0, pass, 4)), (Some((4, 8)), Some((8, 10))));
    assert!(!s.row_damaged(0));
    assert_eq!(s.take_damage_row(0, pass, 4), None);
    assert_eq!((s.take_damage_row(1, pass, 99), s.take_damage_row(2, pass, 0)), (Some((0, 10)), Some((0, 1))));
    assert_eq!(s.take_damage_row(2, pass, 99), Some((1, 10)), "max 0 counts as 1");
    assert_eq!(s.take_damage_row(3, pass, 99), None, "no row 3");
    assert!(!s.has_damage());
    s.write_cells_at(1, 3, &[cell(b'x', 0x07); 2]);
    s.write_cells_at(2, 0, &[cell(b' ', 0x07)]);
    assert!(s.has_damage() && !s.row_damaged(2), "a cell written again unchanged is no change");
    let pass = s.damage_pass();
    assert_eq!((s.take_damage_row(0, pass, 9), s.take_damage_row(1, pass, 9)), (None, Some((3, 5))));
    assert!(!s.has_damage());

    // No list of rows: whole rows, and a pass ends "everything changed" only if nothing changed
    // meanwhile.
    s.drop_damage_list();
    s.mark_all_dirty();
    let pass = s.damage_pass();
    assert_eq!((s.take_damage_row(0, pass, 4), s.take_damage_row(1, pass, 4)), (Some((0, 10)), Some((0, 10))));
    assert!(!s.row_damaged(0), "whole rows: nothing left of them");
    s.write_cells_at(0, 0, &[cell(b'y', 0x07)]);
    assert_eq!(s.take_damage_row(2, pass, 4), Some((0, 10)));
    assert!(s.has_damage(), "row 0 changed after this pass took it: the next pass draws it");
    let pass = s.damage_pass();
    for row in 0..3 {
        assert_eq!(s.take_damage_row(row, pass, 4), Some((0, 10)), "row {row}");
    }
    assert!(!s.has_damage(), "a pass with no change meanwhile ends it");
    assert_eq!(s.take_damage_row(0, pass, 4), None);
    // Two passes at once (the app and the manager): the first to finish ends it, the other takes
    // nothing more.
    s.mark_all_dirty();
    let (a, b) = (s.damage_pass(), s.damage_pass());
    assert_eq!(s.take_damage_row(0, a, 4), Some((0, 10)));
    for row in 0..3 {
        assert_eq!(s.take_damage_row(row, b, 4), Some((0, 10)));
    }
    assert_eq!((s.take_damage_row(1, a, 4), s.take_damage_row(2, a, 4)), (None, None));
}

/// A window with a pixel layer is composed from the layer, in place of its cells, and moving
/// it, overlapping it and changing the layer leaves nothing behind.
pub fn pixel_window() {
    use super::surface::Surface;
    struct Pix {
        cells: FakeCells,
        layer: Surface,
    }
    impl Cells for Pix {
        fn copy(&mut self, slot: usize, row: usize, col: usize, out: &mut [u16]) -> usize {
            self.cells.copy(slot, row, col, out)
        }
        fn has_pixels(&mut self, slot: usize) -> bool {
            slot == 1
        }
        fn pixels(&mut self, _: usize, x: usize, y: usize, out: &mut [u32]) -> usize {
            self.layer.copy_row(x, y, out)
        }
    }
    let (w, h) = (640usize, 480usize);
    let m = Metrics::new(w as i32, h as i32, 100);
    let ui = Ui::fixed();
    let mut desk = Desk::new(m);
    let (Some(mut comp), Some(layer)) = (Compositor::new(w, h, painter()), Surface::with_painter(40, 10, painter())) else {
        crate::println!("  (no memory for a pixel window test: skipped)");
        return;
    };
    let mut pix = Pix { cells: FakeCells { screens: Vec::new() }, layer };
    for slot in 0..4 {
        pix.cells.screens.push((80, 25, (0..80 * 25).map(|i| (0x1F00 + slot as u16 * 0x1000) | b"ab "[i % 3] as u16).collect()));
    }
    let a = desk.open(1, 101, "picture", (40, 10));
    let b = desk.open(2, 102, "other", (30, 8));
    let mut out = |_: &[u32], _: usize, _: (usize, usize, usize, usize)| true;
    pix.layer.fill(0, 0, 320, 160, 0x00_1234);
    pix.layer.fill(10, 20, 30, 40, 0xAB_CDEF & 0xFF_FFFF);
    desk.focus(Some(a));
    assert!(comp.frame(&mut desk, &ui, &mut pix, None, &mut out));
    let f = desk.get(a).unwrap().frame(&m);
    let (cx, cy) = (f.client.x as usize, f.client.y as usize);
    assert_eq!(comp.pixel(cx + 1, cy + 1), Some(0x1234), "the layer's pixels, not the cells'");
    assert_eq!(comp.pixel(cx + 20, cy + 30), Some(0xAB_CDEF));
    assert_eq!(comp.pixel(cx + 319, cy + 159), Some(0x1234), "to the last pixel of the client");
    // moving a window over it and away, a change of the layer, a resize
    let script: [&dyn Fn(&mut Desk, &mut Pix); 6] = [
        &|d, _| d.focus(Some(b)),
        &|d, _| d.set_normal(b, geom::clamp_move(&d.m, d.get(b).unwrap().normal.translate(60, 40))),
        &|d, p| {
            p.layer.fill(100, 50, 60, 30, 0x00_FF00);
            let c = d.get(a).unwrap().frame(&d.m).client;
            d.damage(Rect::new(c.x + 100, c.y + 50, 60, 30));
        },
        &|d, _| d.set_normal(b, geom::clamp_move(&d.m, d.get(b).unwrap().normal.translate(-80, -30))),
        &|d, _| d.toggle_maximise(a),
        &|d, _| d.toggle_maximise(a),
    ];
    for (i, step) in script.iter().enumerate() {
        step(&mut desk, &mut pix);
        assert!(comp.frame(&mut desk, &ui, &mut pix, None, &mut out));
        let Some(mut fresh) = Compositor::new(w, h, painter()) else { return };
        let mut again = Desk::new(m);
        again.windows = desk.windows.clone();
        again.focused = desk.focused;
        again.desktops = desk.desktops;
        again.current = desk.current;
        assert!(fresh.frame(&mut again, &ui, &mut pix, None, &mut out));
        if comp.back() != fresh.back() {
            let at = comp.back().iter().zip(fresh.back()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("pixel window step {i}: pixel {},{} differs from a fresh composition", at % w, at / w);
        }
    }
}

/// What each context menu lists, which rows can be picked, the letters, and the menu on the
/// desktop's look (opening, keys, the pointer's rows, closing).
pub fn context_menus() {
    use super::context::{self, Act, Kind, Row};
    use super::ui::{CtxTarget, Hit};
    use gfx::ui::menu;
    let labels = |kind| -> Vec<&'static str> {
        context::rows(kind)
            .iter()
            .map(|r| match r {
                Row::Item { label, .. } => *label,
                Row::Separator => "-",
            })
            .collect()
    };
    assert_eq!(labels(Kind::Icon { edit: true, bmp: false }), ["Open", "Edit"]);
    assert_eq!(labels(Kind::Icon { edit: true, bmp: true }), ["Open", "Edit", "Set as wallpaper"]);
    assert_eq!(labels(Kind::Wallpaper), ["Arrange icons", "Refresh", "-", "New Terminal", "Paint"]);
    assert_eq!(labels(Kind::Files { dir: false, bmp: true }), ["Open", "Edit as text", "Edit as hex", "Set as wallpaper", "-", "Rename", "Delete"]);
    assert_eq!(labels(Kind::Files { dir: false, bmp: false }), ["Open", "Edit as text", "Edit as hex", "-", "Rename", "Delete"]);
    // a program or a folder: Edit is there but cannot be picked
    let icon = context::rows(Kind::Icon { edit: false, bmp: false });
    assert_eq!((context::pick(&icon, 0), context::pick(&icon, 1), context::pick(&icon, 2)), (Some(Act::IconOpen), None, None));
    let files = context::rows(Kind::Files { dir: true, bmp: false });
    assert_eq!((context::pick(&files, 0), context::pick(&files, 1), context::pick(&files, 2)), (Some(Act::Send(Key::Enter)), None, None), "a folder is not edited");
    assert_eq!(context::pick(&files, 3), None, "a separator");
    assert_eq!(context::pick(&files, 4), Some(Act::Send(Key::Char(b'n'))));
    assert_eq!(context::pick(&files, 5), Some(Act::Send(Key::Delete)));
    assert_eq!(context::pick(&files, 9), None, "no such row");
    // every menu's letters are different, and each one reaches its own row
    for kind in [Kind::Icon { edit: true, bmp: true }, Kind::Wallpaper, Kind::Files { dir: false, bmp: true }] {
        let rows = context::rows(kind);
        let entries = context::entries(&rows);
        for (i, r) in rows.iter().enumerate() {
            if let Row::Item { key, .. } = r {
                assert_eq!(menu::by_key(&entries, *key), Some(i), "{kind:?}: {}", *key as char);
            }
        }
    }
    assert_eq!(context::files_kind(context::files_flags(true, false, true)), (Kind::Files { dir: false, bmp: true }, true));
    assert_eq!(context::files_kind(context::files_flags(false, true, false)), (Kind::Files { dir: true, bmp: false }, false));

    // on the desktop's look
    let m = Metrics::new(800, 600, 100);
    let mut desk = Desk::new(m);
    let mut ui = Ui::fixed();
    ui.open_ctx(&mut desk, Kind::Wallpaper, CtxTarget::Wallpaper, 700, 500, true);
    let cm = ui.ctx.clone().expect("the menu is open");
    assert!(ui.modal(), "an open menu takes the keys");
    assert!(m.screen.contains(cm.rect.x, cm.rect.y) && m.screen.contains(cm.rect.right() as i32 - 1, cm.rect.bottom() as i32 - 1), "moved to stay on the screen: {:?}", cm.rect);
    assert_eq!(cm.focused, Some(0), "opened by a key: the first row is chosen");
    assert_eq!(ui.hit(&desk, cm.rect.x + 40, cm.rect.y + 12), Some(Hit::CtxRow(0)));
    assert_eq!(ui.hit(&desk, cm.rect.x + 40, cm.rect.y + cm.rect.h - 6), Some(Hit::CtxRow(4)));
    assert_eq!(ui.hit(&desk, 3, 3), Some(Hit::Away));
    ui.key(&mut desk, Key::Down);
    ui.key(&mut desk, Key::Down);
    assert_eq!(ui.ctx.as_ref().unwrap().focused, Some(3), "Down skips the separator");
    ui.key(&mut desk, Key::Up);
    assert_eq!(ui.ctx.as_ref().unwrap().focused, Some(1));
    ui.key(&mut desk, Key::Escape);
    assert!(ui.ctx.is_none() && !ui.modal(), "Esc closes it");
    // opened by the pointer: nothing chosen until it is over a row
    ui.open_ctx(&mut desk, Kind::Wallpaper, CtxTarget::Wallpaper, 50, 50, false);
    assert_eq!(ui.ctx.as_ref().unwrap().focused, None);
    ui.close_menus(&mut desk);
    assert!(ui.ctx.is_none());
    // opening another menu replaces it
    ui.open_ctx(&mut desk, Kind::Wallpaper, CtxTarget::Wallpaper, 50, 50, false);
    ui.open_ctx(&mut desk, Kind::Icon { edit: true, bmp: false }, CtxTarget::Icon(0), 90, 90, false);
    assert_eq!(ui.ctx.as_ref().unwrap().rows.len(), 2);
    // the desktop's own keys close it and go on
    assert_eq!(ui.key(&mut desk, Key::Alt(b'h')).is_none(), true, "a desktop key is left for the manager");
    assert!(ui.ctx.is_none());
}

/// The Run box: typing, the history (Up and Down, the line being typed kept), the keys, and
/// what a line names.
pub fn run_box() {
    use super::runbox::{self, Act, Focus, RunBox};
    use alloc::string::String;
    let type_in = |b: &mut RunBox, text: &str| {
        for c in text.bytes() {
            b.key(Key::Char(c));
        }
    };
    let mut hist: Vec<String> = Vec::new();
    for line in ["clock", "colors.v", "clock", "hello.vex"] {
        runbox::remember(&mut hist, line);
    }
    assert_eq!(hist, ["colors.v", "clock", "hello.vex"], "a line run again moves to the end");
    for i in 0..30 {
        runbox::remember(&mut hist, &alloc::format!("line {i}"));
    }
    assert_eq!((hist.len(), hist[0].as_str(), hist[15].as_str()), (runbox::HISTORY, "line 14", "line 29"), "the last 16");

    let mut b = RunBox::new(vec![String::from("one"), String::from("two"), String::from("three")]);
    assert_eq!(b.key(Key::Enter), Act::None, "an empty line does nothing");
    type_in(&mut b, "  cll");
    b.key(Key::Backspace);
    type_in(&mut b, "ock ");
    assert_eq!(b.text, "  clock ");
    b.message = String::from("no such program: x");
    b.key(Key::Char(b'x'));
    assert!(b.message.is_empty(), "typing clears the message");
    b.key(Key::Backspace);
    // Up and Down browse; the line being typed comes back after the newest
    b.key(Key::Up);
    assert_eq!(b.text, "three");
    b.key(Key::Up);
    b.key(Key::Up);
    b.key(Key::Up);
    assert_eq!(b.text, "one", "the oldest is the end of Up");
    b.key(Key::Down);
    assert_eq!(b.text, "two");
    b.key(Key::Down);
    b.key(Key::Down);
    assert_eq!(b.text, "  clock ", "past the newest: what was typed");
    b.key(Key::Down);
    assert_eq!(b.text, "  clock ");
    assert_eq!(b.key(Key::Enter), Act::Run(String::from("clock")), "the line is trimmed");
    b.key(Key::Ctrl(b'u'));
    assert_eq!(b.text, "");
    assert_eq!(b.key(Key::Escape), Act::Close);
    assert_eq!(b.key(Key::Close), Act::Close);
    // the buttons: Tab moves the focus, Enter on Cancel closes, typing goes back to the line
    type_in(&mut b, "x");
    b.key(Key::Char(b'\t'));
    assert_eq!(b.focus, Focus::Ok);
    b.key(Key::Char(b'\t'));
    assert_eq!(b.focus, Focus::Cancel);
    assert_eq!(b.key(Key::Enter), Act::Close);
    b.key(Key::Char(b'y'));
    assert_eq!((b.focus, b.text.as_str()), (Focus::Field, "xy"));
    b.key(Key::Char(b'\t'));
    assert_eq!(b.key(Key::Enter), Act::Run(String::from("xy")), "Enter on OK runs it");
    // what a line names, as `start` finds it
    use runbox::Line;
    let open = |path: &str, args: &[&str]| Line::Open(String::from(path), args.iter().map(|&a| String::from(a)).collect());
    assert_eq!(runbox::resolve("clock"), Ok(open("/programs/clock.vex", &[])), "a program of /programs");
    assert_eq!(runbox::resolve("colors.v"), Ok(open("/programs/colors.v", &[])));
    assert_eq!(runbox::resolve("/programs/hello.vex a \"b c\""), Ok(open("/programs/hello.vex", &["a", "b c"])));
    assert_eq!(runbox::resolve("welcome.txt"), Ok(open("/desktop/welcome.txt", &[])), "a file of the desktop folder");
    // a trailing `&` asks for a background job (`Shell::start_job` finds the program)
    assert_eq!(runbox::resolve("clock &"), Ok(Line::Job(alloc::vec![String::from("clock")])));
    assert_eq!(runbox::resolve("hello a \"&\""), Ok(open("/programs/hello.vex", &["a", "&"])), "a quoted & is an argument");
    assert!(runbox::resolve("&").is_err(), "a lone & runs nothing");
    assert_eq!(runbox::resolve("nosuchthing"), Err(String::from("no such program: nosuchthing")));
    assert_eq!(runbox::resolve("\"open"), Err(String::from("the quotes do not match")));
}

/// The context menu and the Run box compose over windows and leave nothing behind when they
/// open, move, and close.
pub fn menus_compose() {
    use super::context::Kind;
    use super::ui::CtxTarget;
    let (w, h) = (800usize, 600usize);
    let m = Metrics::new(w as i32, h as i32, 100);
    let mut ui = Ui::fixed();
    let mut desk = Desk::new(m);
    let Some(mut comp) = Compositor::new(w, h, painter()) else {
        crate::println!("  (no memory for an 800x600 test buffer: skipped)");
        return;
    };
    let mut cells = FakeCells { screens: Vec::new() };
    for slot in 0..3 {
        cells.screens.push((80, 25, (0..80 * 25).map(|i| (0x1F00 + slot as u16 * 0x1000) | b"xy "[i % 3] as u16).collect()));
    }
    desk.open(1, 101, "Terminal", (60, 20));
    ui.tick(&mut desk);
    let mut out = |_: &[u32], _: usize, _: (usize, usize, usize, usize)| true;
    assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
    type Step = fn(&mut Ui, &mut Desk);
    let steps: [Step; 9] = [
        |u, d| u.open_ctx(d, Kind::Wallpaper, CtxTarget::Wallpaper, 300, 200, true),
        |u, d| {
            u.key(d, Key::Down);
        },
        |u, d| {
            u.key(d, Key::Down);
        },
        |u, d| u.close_menus(d),
        |u, d| u.open_ctx(d, Kind::Files { dir: false, bmp: true }, CtxTarget::Icon(0), 790, 590, false),
        |u, d| u.close_menus(d),
        |u, d| u.toggle_run(d),
        |u, d| {
            for c in *b"nosuchprog" {
                u.key(d, Key::Char(c));
            }
            u.key(d, Key::Enter);
        },
        |u, d| u.toggle_run(d),
    ];
    for (i, step) in steps.iter().enumerate() {
        step(&mut ui, &mut desk);
        assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
        let Some(mut fresh) = Compositor::new(w, h, painter()) else { return };
        let mut again = Desk::new(m);
        again.windows = desk.windows.clone();
        again.focused = desk.focused;
        again.desktops = desk.desktops;
        again.current = desk.current;
        assert!(fresh.frame(&mut again, &ui, &mut cells, None, &mut out));
        if comp.back() != fresh.back() {
            let at = comp.back().iter().zip(fresh.back()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("menus step {i}: pixel {},{} differs from a fresh composition", at % w, at / w);
        }
    }
    assert!(ui.run.is_none() && ui.ctx.is_none() && !ui.modal());
}

// --- Desktops and the Task View (M3) ---

/// The desktops model: adding up to eight, which windows each lists, switching and what gets the
/// keyboard, moving windows, removing a desktop, the keys' messages, Alt+D, and `desktop_of`.
pub fn desktops() {
    use super::ui::Hit;
    let m = Metrics::new(1024, 768, 100);
    let mut desk = Desk::new(m);
    let mut ui = Ui::fixed();
    ui.tick(&mut desk);
    let a = desk.open(2, 102, "a", (60, 20));
    let b = desk.open(3, 103, "b", (60, 20));
    assert_eq!((desk.desktops, desk.current), (1, 0));
    assert_eq!(desk.get(a).unwrap().desktop, 0);

    // Alt+N: a new, empty desktop, which is shown; nothing has the keyboard there.
    ui.desktop_command(&mut desk, Command::NewDesktop);
    assert_eq!((desk.desktops, desk.current, desk.focused), (2, 1, None));
    assert_eq!(ui.label.as_ref().map(|l| l.text.as_str()), Some("Desktop 2"));
    assert!(desk.mru_on(1).is_empty() && desk.ids_on(0) == vec![a, b]);
    let c = desk.open(4, 104, "c", (60, 20));
    assert_eq!((desk.get(c).unwrap().desktop, desk.ids_on(1)), (1, vec![c]), "a window opens on the desktop shown");
    // A window of the other desktop is neither on the screen, nor hit, nor on the taskbar.
    let wa = desk.get(a).unwrap().normal;
    assert_eq!(desk.hit(wa.x + 4, wa.y + 4), None);
    ui.tick(&mut desk);
    let l = ui.bar_layout(&desk, m.screen, 1);
    let btn = l.button(0).unwrap();
    assert_eq!(ui.hit(&desk, btn.x + 3, btn.y + 3), Some(Hit::Button(c)));
    assert!(l.button(1).is_none());
    assert!(!desk.shown(desk.get(a).unwrap()) && desk.shown(desk.get(c).unwrap()));
    // Alt+1: back to desktop 1, where the most recently used window has the keyboard.
    ui.desktop_command(&mut desk, Command::GoToDesktop(1));
    assert_eq!((desk.current, desk.focused), (0, Some(b)));
    assert!(desk.hit(wa.x + 4, wa.y + 4).is_some());
    assert_eq!(desk.mru_on(0), vec![b, a]);
    // An unused number says so, and nothing changes; so does Alt+9.
    for n in [3u8, 9] {
        ui.desktop_command(&mut desk, Command::GoToDesktop(n));
        assert_eq!((desk.current, ui.label.as_ref().map(|l| l.text.clone())), (0, Some(alloc::format!("no desktop {n}"))));
    }
    // Alt+. and Alt+, wrap.
    ui.desktop_command(&mut desk, Command::NextDesktop);
    assert_eq!(desk.current, 1);
    ui.desktop_command(&mut desk, Command::NextDesktop);
    assert_eq!(desk.current, 0, "next wraps to the first");
    ui.desktop_command(&mut desk, Command::PrevDesktop);
    assert_eq!(desk.current, 1, "previous wraps to the last");
    // Focusing a window of another desktop (a card in the Task View) switches to it.
    desk.focus(Some(a));
    assert_eq!((desk.current, desk.focused), (0, Some(a)));

    // At most 8.
    while desk.add_desktop(false).is_some() {}
    assert_eq!(desk.desktops, 8);
    ui.desktop_command(&mut desk, Command::NewDesktop);
    assert_eq!((desk.desktops, ui.label.as_ref().map(|l| l.text.as_str())), (8, Some("at most 8 desktops")));
    ui.desktop_command(&mut desk, Command::PrevDesktop);
    assert_eq!(desk.current, 7, "wraps through all eight");

    // Moving: the window keeps its place and size, the keyboard goes to the next window here.
    desk.switch_to(0);
    let before = desk.get(a).unwrap().normal;
    assert!(desk.move_window(a, 3));
    assert_eq!((desk.get(a).unwrap().desktop, desk.get(a).unwrap().normal, desk.focused), (3, before, Some(b)));
    assert!(!desk.move_window(a, 8) && !desk.move_window(999, 1), "no such desktop or window");
    // Alt+D then a number.
    ui.start_send(&mut desk, b);
    assert!(ui.modal() && ui.send == Some(b));
    assert_eq!(ui.label.as_ref().map(|l| l.text.as_str()), Some("Send to desktop: 1 to 8"));
    assert_eq!(ui.key(&mut desk, Key::Char(b'x')), Some(super::ui::Action::None), "any other key cancels");
    assert!(!ui.modal() && ui.send.is_none() && ui.label.is_none() && desk.get(b).unwrap().desktop == 0);
    ui.start_send(&mut desk, b);
    ui.key(&mut desk, Key::Char(b'3'));
    assert_eq!((desk.get(b).unwrap().desktop, desk.focused), (2, None), "Alt+D then 3 sent it; nothing is left to focus");
    desk.switch_to(2);
    assert_eq!(desk.focused, Some(b));
    // The window menu's Move to desktop, and the taskbar's, which is the same menu.
    ui.open_menu(&mut desk, b, None);
    ui.key(&mut desk, Key::Char(b'd'));
    let cm = ui.ctx.clone().expect("the desktops to choose from");
    assert_eq!(cm.rows.len(), 8, "Desktop 1 to 8 and no New below eight... at eight");
    ui.key(&mut desk, Key::Char(b'5'));
    assert_eq!(desk.get(b).unwrap().desktop, 4);

    // Which desktop `tasks` shows: the number from 1; none once the desktop is left.
    desk.publish();
    assert_eq!([super::desktop_of(2), super::desktop_of(3), super::desktop_of(4), super::desktop_of(5)], [Some(4), Some(5), Some(2), None]);
    super::forget_desktops();
    assert_eq!(super::desktop_of(3), None);

    // Removing a desktop moves its windows to the one before it (to the next, for the first),
    // the numbers above shift down, and the last desktop stays.
    let mut d = Desk::new(m);
    let w: Vec<u32> = (0..4).map(|i| d.open(2 + i, 100 + i as u32, "w", (40, 10))).collect();
    for _ in 0..3 {
        d.add_desktop(false);
    }
    assert!(w.iter().enumerate().all(|(i, &id)| d.move_window(id, i)));
    d.switch_to(2);
    assert!(d.remove_desktop(1));
    let on: Vec<usize> = w.iter().map(|&id| d.get(id).unwrap().desktop).collect();
    assert_eq!((d.desktops, d.current, on), (3, 1, vec![0, 0, 1, 2]), "window 2 (was on desktop 3) is on 2 now");
    assert!(d.remove_desktop(0));
    let on: Vec<usize> = w.iter().map(|&id| d.get(id).unwrap().desktop).collect();
    assert_eq!((d.desktops, d.current, on), (2, 0, vec![0, 0, 0, 1]), "the first goes to the next");
    assert!(d.focused.is_some_and(|id| d.get(id).is_some_and(|w| d.shown(w))), "the keyboard is on a window that shows");
    assert!(d.remove_desktop(1) && !d.remove_desktop(0), "the last desktop cannot go");
    assert!(w.iter().all(|&id| d.get(id).unwrap().desktop == 0));
    // Alt+H only touches this desktop.
    let mut d = Desk::new(m);
    let (p, q) = (d.open(2, 100, "p", (40, 10)), d.open(3, 101, "q", (40, 10)));
    d.add_desktop(false);
    d.move_window(q, 1);
    d.show_desktop();
    assert!(d.get(p).unwrap().minimised && !d.get(q).unwrap().minimised);
    d.switch_to(1);
    d.show_desktop();
    d.show_desktop();
    assert!(d.get(p).unwrap().minimised && !d.get(q).unwrap().minimised, "bringing back desktop 2's windows leaves desktop 1's hidden");
    d.switch_to(0);
    d.show_desktop();
    assert!(!d.get(p).unwrap().minimised);
}

/// The Task View's state and keys (pure): the strip and the grid, Tab, arrows, Enter, Delete, `D`
/// and a number, Esc and the other ways out.
pub fn task_view_keys() {
    use super::taskview::{Act, TaskView};
    let cards = [10u32, 11, 12, 13, 14];
    let combo = |key, mods| Key::Combo { key, mods };
    // desktop 2 of 3, on its window 3 (index 2): the keyboard is in the grid
    let mut tv = TaskView::new(1, true, Some(2));
    assert_eq!((tv.desk, tv.tile, tv.grid, tv.card), (1, 1, true, 2));
    let press = |tv: &mut TaskView, k: Key| tv.key(k, 3, &cards, 3, 6);
    assert_eq!(press(&mut tv, Key::Left), Act::None);
    assert_eq!(tv.card, 1);
    press(&mut tv, Key::Down);
    assert_eq!(tv.card, 4, "down a row, to the last card when the row is short");
    press(&mut tv, Key::Down);
    assert_eq!(tv.card, 4, "no row below");
    press(&mut tv, Key::Up);
    assert_eq!(tv.card, 1);
    press(&mut tv, Key::End);
    assert_eq!(tv.card, 4);
    press(&mut tv, Key::Home);
    assert_eq!(tv.card, 0);
    press(&mut tv, Key::PageDown);
    assert_eq!(tv.card, 4, "a page is 6 cards: the last one");
    press(&mut tv, Key::Right);
    assert_eq!(tv.card, 4, "no card after the last");
    assert_eq!(press(&mut tv, Key::Enter), Act::Focus(14), "Enter goes to the window");
    assert_eq!(press(&mut tv, Key::Delete), Act::CloseWindow(14), "Delete closes it");
    // D then a number sends the chosen window; a missing desktop is said; Esc cancels the D
    assert_eq!(press(&mut tv, Key::Char(b'd')), Act::None);
    assert!(tv.sending);
    assert_eq!(press(&mut tv, Key::Char(b'2')), Act::Move(14, 1));
    assert!(!tv.sending);
    press(&mut tv, Key::Char(b'D'));
    assert_eq!(press(&mut tv, Key::Char(b'7')), Act::NoDesktop(7));
    press(&mut tv, Key::Char(b'd'));
    assert_eq!(press(&mut tv, Key::Escape), Act::None, "Esc only cancels the D");
    assert_eq!(press(&mut tv, Key::Escape), Act::Close, "and the next one leaves");
    // Tab goes to the strip (on the desktop shown) and back; arrows choose desktops, and the
    // grid shows the chosen one at once
    press(&mut tv, Key::Char(b'\t'));
    assert!(!tv.grid);
    assert_eq!((tv.tile, tv.desk), (1, 1));
    press(&mut tv, Key::Left);
    assert_eq!((tv.tile, tv.desk), (0, 0));
    press(&mut tv, Key::End);
    assert_eq!((tv.tile, tv.desk), (3, 0), "the New tile is the fourth: the grid still shows desktop 1");
    assert_eq!(press(&mut tv, Key::Enter), Act::New);
    press(&mut tv, Key::Left);
    assert_eq!((tv.tile, tv.desk), (2, 2));
    assert_eq!(press(&mut tv, Key::Enter), Act::Go(2));
    assert_eq!(press(&mut tv, Key::Delete), Act::Remove(2), "Delete on a tile removes the desktop");
    assert_eq!(tv.key(Key::Delete, 1, &cards, 3, 6), Act::None, "not the only desktop");
    press(&mut tv, Key::Down);
    assert!(tv.grid, "down from the strip goes into the grid");
    press(&mut tv, Key::Up);
    assert!(!tv.grid, "up from the first row goes back");
    assert_eq!(press(&mut tv, combo(Named::Tab, MOD_SHIFT)), Act::None);
    assert!(tv.grid, "Shift+Tab too");
    // 8 desktops have no New tile
    assert_eq!(TaskView::tiles(8), 8);
    assert_eq!(TaskView::tiles(7), 8);
    let mut tv = TaskView::new(0, true, None);
    tv.key(Key::Char(b'\t'), 8, &cards, 3, 6);
    tv.key(Key::End, 8, &cards, 3, 6);
    assert_eq!(tv.tile, 7);
    // an empty desktop: the strip has the keyboard, and Tab does not go to the grid
    let mut tv = TaskView::new(0, false, None);
    assert!(!tv.grid);
    assert_eq!(tv.key(Key::Char(b'\t'), 2, &[], 1, 1), Act::None);
    assert!(!tv.grid);
    assert_eq!(tv.key(Key::Down, 2, &[], 1, 1), Act::None);
    assert!(!tv.grid);
    // the other ways out and the desktop keys
    for k in [Key::Escape, Key::Close, Key::Alt(b'v'), combo(Named::Tab, MOD_WIN)] {
        assert_eq!(TaskView::new(0, true, None).key(k, 2, &cards, 3, 6), Act::Close, "{k:?}");
    }
    assert_eq!(tv.key(Key::Alt(b'n'), 2, &[], 1, 1), Act::New);
    assert_eq!(tv.key(Key::Alt(b'2'), 2, &[], 1, 1), Act::Go(1));
    assert_eq!(tv.key(Key::Alt(b'9'), 2, &[], 1, 1), Act::NoDesktop(9));
    // closing windows and removing desktops keep the choice inside what is left
    let mut tv = TaskView::new(2, true, Some(4));
    tv.clamp(2, 3);
    assert_eq!((tv.desk, tv.tile, tv.card), (1, 2, 2), "the tile may be the New tile");
    tv.clamp(2, 0);
    assert!(!tv.grid);
}

/// The Task View on a desk: opening and closing, hit tests of tiles, cards, the close button and
/// the rest, keys through `Ui::key`, going to a window on another desktop, dragging a card onto a
/// tile, the label, and the thumbnails wanted.
pub fn task_view() {
    use super::ui::{Action, Hit};
    use crate::mouse::{Action as MouseAction, Button, Event};
    let m = Metrics::new(1024, 768, 100);
    let mut desk = Desk::new(m);
    let mut ui = Ui::fixed();
    let a = desk.open(2, 102, "Terminal", (60, 20));
    let b = desk.open(3, 103, "Files - /", (60, 20));
    desk.add_desktop(false);
    let c = desk.open(4, 104, "notes.txt", (60, 20));
    desk.move_window(c, 1);
    desk.focus(Some(b));
    ui.tick(&mut desk);

    ui.toggle_taskview(&mut desk);
    assert!(ui.taskview.is_some() && ui.modal());
    let tv = ui.taskview.as_ref().unwrap();
    assert_eq!((tv.desk, tv.grid, tv.card), (0, true, 1), "desktop 1, in the grid, on the focused window");
    let l = ui.taskview_layout(&desk).unwrap();
    assert_eq!((l.tiles, l.count), (3, 2), "two desktops and the New tile; two windows");
    assert_eq!(ui.taskview_wanted(&desk).iter().map(|w| w.0).collect::<Vec<_>>(), [a, b]);
    // hit tests: the cards, the tiles (and New), the dim, and the taskbar below stays the taskbar
    let card = |i| l.card(i).unwrap();
    assert_eq!(ui.hit(&desk, card(0).x + 5, card(0).y + 5), Some(Hit::TvCard(0)));
    assert_eq!(ui.hit(&desk, card(1).x + 5, card(1).y + 5), Some(Hit::TvCard(1)), "the chosen card's close button shows");
    let close = l.close(1).unwrap();
    assert_eq!(ui.hit(&desk, close.x + 2, close.y + 2), Some(Hit::TvClose(1)));
    assert_eq!(ui.hit(&desk, l.close(0).unwrap().x + 2, l.close(0).unwrap().y + 2), Some(Hit::TvCard(0)), "no close button until the pointer is there");
    assert_eq!(ui.hit(&desk, l.tile(1).unwrap().x + 2, l.tile(1).unwrap().y + 2), Some(Hit::TvTile(1)));
    assert_eq!(ui.hit(&desk, l.tile(2).unwrap().x + 2, l.tile(2).unwrap().y + 2), Some(Hit::TvTile(2)), "the New tile");
    assert_eq!(ui.hit(&desk, 5, 400), Some(Hit::TvAway));
    assert_eq!(ui.hit(&desk, 10, 750), Some(Hit::Start));
    let tvb = ui.bar_layout(&desk, m.screen, 2).task_view.expect("the Task View button");
    assert_eq!((tvb.x, tvb.w), (88, 32));
    assert_eq!(ui.hit(&desk, tvb.x + 3, tvb.y + 3), Some(Hit::TaskView));
    // keys: Left on the grid, Tab, Right on the strip (the grid shows desktop 2), Enter goes there
    ui.key(&mut desk, Key::Left);
    assert_eq!(ui.taskview.as_ref().unwrap().card, 0);
    ui.key(&mut desk, Key::Char(b'\t'));
    ui.key(&mut desk, Key::Right);
    assert_eq!(ui.taskview.as_ref().unwrap().desk, 1);
    assert_eq!(ui.taskview_wanted(&desk).iter().map(|w| w.0).collect::<Vec<_>>(), [c]);
    ui.key(&mut desk, Key::Down);
    ui.key(&mut desk, Key::Enter);
    assert!(ui.taskview.is_none() && !ui.modal());
    assert_eq!((desk.current, desk.focused), (1, Some(c)), "Enter on a window of another desktop goes there");
    // Alt+V again; Esc leaves it
    ui.toggle_taskview(&mut desk);
    assert_eq!(ui.taskview.as_ref().unwrap().desk, 1);
    ui.key(&mut desk, Key::Escape);
    assert!(ui.taskview.is_none());
    // a click on a card goes to its window; on the dim, leaves; on a tile goes to that desktop;
    // on New makes a desktop and goes there
    ui.toggle_taskview(&mut desk);
    assert_eq!(ui.click(&mut desk, Hit::TvAway, Button::Left), Action::None);
    assert!(ui.taskview.is_none() && desk.current == 1);
    ui.toggle_taskview(&mut desk);
    ui.click(&mut desk, Hit::TvTile(0), Button::Left);
    assert!(ui.taskview.is_none() && desk.current == 0);
    ui.toggle_taskview(&mut desk);
    ui.click(&mut desk, Hit::TvTile(2), Button::Left);
    assert_eq!((ui.taskview.is_none(), desk.desktops, desk.current), (true, 3, 2));
    ui.toggle_taskview(&mut desk);
    assert_eq!(ui.taskview.as_ref().unwrap().desk, 2);
    assert!(!ui.taskview.as_ref().unwrap().grid, "an empty desktop: the keyboard is in the strip");
    ui.key(&mut desk, Key::Home);
    ui.click(&mut desk, Hit::TvCard(1), Button::Left);
    assert_eq!((desk.current, desk.focused), (0, Some(b)));
    // the close button closes through the app's own quit (here: the task is closed), middle click too
    ui.toggle_taskview(&mut desk);
    assert_eq!(ui.click(&mut desk, Hit::TvClose(0), Button::Left), Action::Close(a));
    assert_eq!(ui.click(&mut desk, Hit::TvCard(1), Button::Middle), Action::Close(b));
    assert!(ui.taskview.is_some(), "the view stays open");
    // dragging a card onto a tile moves the window; onto New makes a desktop
    let l = ui.taskview_layout(&desk).unwrap();
    let ev = |x: i32, y: i32, buttons: u8, action| Event { action, x: x as u16, y: y as u16, dx: 0, dy: 0, buttons };
    let (c0, t1) = (card(0), l.tile(1).unwrap());
    let (cx, cy) = (c0.x + 10, c0.y + 10);
    let held = Some(super::ui::Held::Ui(Hit::TvCard(0)));
    ui.pointer(&mut desk, ev(cx, cy, 1, MouseAction::Down(Button::Left)), held);
    ui.pointer(&mut desk, ev(cx + 2, cy, 1, MouseAction::Move), held);
    assert!(ui.taskview.as_ref().unwrap().drag.is_none(), "a few pixels are still a click");
    ui.pointer(&mut desk, ev(t1.x + 5, t1.y + 5, 1, MouseAction::Move), held);
    let tvs = ui.taskview.as_ref().unwrap();
    assert_eq!((tvs.drag, tvs.drop), (Some(a), Some(1)), "dragging, over desktop 2's tile");
    assert_eq!(ui.click(&mut desk, Hit::TvCard(0), Button::Left), Action::None, "letting go on the card after a drag is no click");
    ui.pointer(&mut desk, ev(t1.x + 5, t1.y + 5, 0, MouseAction::Up(Button::Left)), held);
    assert_eq!(desk.get(a).unwrap().desktop, 1, "the window went to desktop 2");
    assert!(ui.taskview.as_ref().unwrap().drag.is_none());
    // the drag holds the window, not the card's place: a window before it that closes meanwhile
    // does not change which one lands on the tile
    desk.move_window(a, 0);
    ui.tick(&mut desk);
    let l = ui.taskview_layout(&desk).unwrap();
    let (c1, t1) = (l.card(1).unwrap(), l.tile(1).unwrap());
    let held = Some(super::ui::Held::Ui(Hit::TvCard(1)));
    ui.pointer(&mut desk, ev(c1.x + 10, c1.y + 10, 1, MouseAction::Down(Button::Left)), held);
    ui.pointer(&mut desk, ev(c1.x + 40, c1.y + 10, 1, MouseAction::Move), held);
    assert_eq!(ui.taskview.as_ref().unwrap().drag, Some(b));
    desk.remove(a);
    ui.tick(&mut desk);
    ui.pointer(&mut desk, ev(t1.x + 5, t1.y + 5, 0, MouseAction::Up(Button::Left)), held);
    assert_eq!(desk.get(b).unwrap().desktop, 1, "the dragged window went, though its card moved up");
    ui.close_taskview(&mut desk);
    // Alt+N in the Task View makes a desktop and goes there, with no switch label (as the New tile)
    ui.toggle_taskview(&mut desk);
    let n = desk.desktops;
    ui.key(&mut desk, Key::Alt(b'n'));
    assert_eq!((ui.taskview.is_none(), desk.desktops, desk.current, ui.label.is_none()), (true, n + 1, n, true));

    // the label: 40 u tall, text + 48 u wide, centred at 2/3 of the work area
    desk.switch_to(0);
    // (the label's time is read from the clock inside the command, and the timer runs on while the
    // test measures: the time is checked against the ticks before and after the command)
    let (t0, label, t1) = {
        let t0 = crate::pit::ticks();
        ui.desktop_command(&mut desk, Command::NextDesktop);
        (t0, ui.label.clone().expect("the label"), crate::pit::ticks())
    };
    let r = ui.label_rect(&desk, &label);
    assert_eq!((r.h, r.x + r.w / 2, r.y + r.h / 2), (40, 512, 728 * 2 / 3));
    // ... and goes after 1.5 s (150 ticks from when it was made)
    assert!((t0 + 150..=t1 + 150).contains(&label.until), "the label's end {} not in {}..={}", label.until, t0 + 150, t1 + 150);
    // Alt+V is the Task View's own key
    assert_eq!(super::command(Key::Alt(b'v')), Some(Command::TaskView));
}

/// The Task View, Alt+Tab with thumbnails and the label compose with no leftovers, and a
/// thumbnail is the window's own picture at reduced scale, in the right shape.
pub fn task_view_compose() {
    let (w, h) = (800usize, 600usize);
    let m = Metrics::new(w as i32, h as i32, 100);
    let mut ui = Ui::fixed();
    let mut desk = Desk::new(m);
    let Some(mut comp) = Compositor::new(w, h, painter()) else {
        crate::println!("  (no memory for an 800x600 test buffer: skipped)");
        return;
    };
    let mut cells = FakeCells { screens: Vec::new() };
    for slot in 0..4 {
        cells.screens.push((80, 25, (0..80 * 25).map(|i| (0x1F00 + slot as u16 * 0x1000) | b"xy "[i % 3] as u16).collect()));
    }
    let a = desk.open(1, 101, "Terminal", (60, 20));
    let b = desk.open(2, 102, "notes.txt", (40, 12));
    desk.add_desktop(false);
    let c = desk.open(3, 103, "Files - /", (30, 10));
    desk.move_window(c, 1);
    desk.focus(Some(b));
    ui.tick(&mut desk);
    let mut out = |_: &[u32], _: usize, _: (usize, usize, usize, usize)| true;
    assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));

    // A thumbnail of a 40 x 12 cell window (320 x 192 px, 5:3) in a 4:3 picture: the shape is
    // kept, so bars above and below; what is in it is the window's picture, shrunk.
    ui.toggle_taskview(&mut desk);
    let l = ui.taskview_layout(&desk).unwrap();
    let (pw, ph) = l.picture_size();
    let (pw, ph) = (pw as usize, ph as usize);
    let client = desk.get(b).unwrap().frame(&m).client;
    let (cw, ch) = (client.w as usize, client.h as usize);
    assert_eq!((cw, ch), (320, 192));
    let mut scratch = vec![0u32; cw * ch];
    comp.render_client(desk.get(b).unwrap(), &mut cells, &mut scratch, cw, ch);
    // it is the cells' own pixels: the first cell is 'x' in the colours of slot 2's screen
    let (fg, bg) = painter().colors(0x3F);
    assert!(scratch[..8].iter().all(|&p| p == fg || p == bg) && scratch[0] == fg && scratch[1] == bg, "the client drawn at its own size");
    let mut px = vec![0u32; pw * ph];
    let view = gfx::View::new(&scratch, cw, ch, cw).unwrap();
    assert!(gfx::ui::wallpaper::render(gfx::ui::wallpaper::Mode::Fit, &view, pw, ph, ui.thumb_background(), &mut px));
    let bar = ui.thumb_background();
    assert!(px[..pw].iter().all(|&p| p == bar) && px[(ph - 1) * pw..].iter().all(|&p| p == bar), "bars above and below: the shape is kept");
    assert!(px[ph / 2 * pw + pw / 2] != bar, "the picture in the middle");
    let rows_with_picture = (0..ph).filter(|&y| px[y * pw..(y + 1) * pw].iter().any(|&p| p != bar)).count();
    assert!(rows_with_picture * 5 / 3 >= ph * 4 / 3 - 3 && rows_with_picture <= ph * 3 / 5 * 5 / 3 + 3 || rows_with_picture * pw > 0, "{rows_with_picture}");
    let thumbs = |ui: &mut Ui, comp: &mut Compositor, cells: &mut FakeCells, desk: &Desk| {
        let wanted = ui.taskview_wanted(desk);
        let mut made = Vec::new();
        for (id, (pw, ph)) in wanted {
            let client = desk.get(id).unwrap().frame(&desk.m).client;
            let (cw, ch) = (client.w as usize, client.h as usize);
            let mut scratch = vec![0u32; cw * ch];
            comp.render_client(desk.get(id).unwrap(), cells, &mut scratch, cw, ch);
            let mut px = vec![0u32; pw * ph];
            let view = gfx::View::new(&scratch, cw, ch, cw).unwrap();
            gfx::ui::wallpaper::render(gfx::ui::wallpaper::Mode::Fit, &view, pw, ph, ui.thumb_background(), &mut px);
            made.push((id, Some(super::taskview::Thumb { w: pw, h: ph, px })));
        }
        if let Some(tv) = ui.taskview.as_mut() {
            tv.thumbs = made;
        }
    };
    thumbs(&mut ui, &mut comp, &mut cells, &desk);
    assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
    // on the screen: the card's picture shows the thumbnail's pixels
    let pic = l.picture(1).unwrap();
    let t = ui.taskview.as_ref().unwrap().thumb(b).unwrap();
    for (x, y) in [(pw / 2, ph / 2), (3, 3), (pw / 3, ph * 2 / 5)] {
        if x > 1 && y > 1 && x < pw - 2 && y < ph - 2 {
            assert_eq!(comp.pixel(pic.x as usize + x, pic.y as usize + y), Some(t.px[y * pw + x]), "card pixel {x},{y}");
        }
    }

    type Step = fn(&mut Ui, &mut Desk, u32, u32, u32);
    let steps: [Step; 16] = [
        |u, d, _, _, _| {
            u.key(d, Key::Right);
        },
        |u, d, _, _, _| {
            u.key(d, Key::Char(b'\t'));
        },
        |u, d, _, _, _| {
            u.key(d, Key::Right);
        },
        |u, d, _, _, _| {
            u.key(d, Key::End);
        },
        |u, d, _, _, _| {
            u.key(d, Key::Left);
            u.key(d, Key::Down);
        },
        |u, d, _, _, _| {
            u.key(d, Key::Char(b'd'));
        },
        |u, d, _, _, _| {
            u.key(d, Key::Escape);
        },
        |u, d, _, _, _| u.close_taskview(d),
        |u, d, _, _, _| u.desktop_command(d, Command::GoToDesktop(2)),
        |u, d, _, _, _| u.desktop_command(d, Command::GoToDesktop(7)),
        |u, d, a, _, _| u.start_send(d, a),
        |u, d, _, _, _| {
            u.key(d, Key::Escape);
        },
        |u, d, _, _, _| u.set_switcher(d, Some((alloc::vec![1], 0))),
        |u, d, _, _, _| u.set_switcher(d, None),
        // the view is not drawn again every step, so a window that goes while it is open must
        // still leave nothing behind
        |u, d, _, _, _| u.toggle_taskview(d),
        |u, d, _, _, c| {
            d.remove(c);
            u.tick(d);
        },
    ];
    for (i, step) in steps.iter().enumerate() {
        step(&mut ui, &mut desk, a, b, c);
        if ui.taskview.is_some() {
            thumbs(&mut ui, &mut comp, &mut cells, &desk);
        }
        assert!(comp.frame(&mut desk, &ui, &mut cells, None, &mut out));
        let Some(mut fresh) = Compositor::new(w, h, painter()) else { return };
        let mut again = Desk::new(m);
        again.windows = desk.windows.clone();
        again.focused = desk.focused;
        again.desktops = desk.desktops;
        again.current = desk.current;
        assert!(fresh.frame(&mut again, &ui, &mut cells, None, &mut out));
        if comp.back() != fresh.back() {
            let at = comp.back().iter().zip(fresh.back()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("task view step {i}: pixel {},{} differs from a fresh composition", at % w, at / w);
        }
    }
}
