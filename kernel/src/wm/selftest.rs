//! Boot self-tests of the windowed desktop. The pure ones (geometry, hit tests, focus, keys,
//! composing into a heap buffer) run on every boot; `live` starts the real desktop and drives
//! it with injected keys and mouse packets (QEMU only: it switches the display mode).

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
        (Key::Alt(b'9'), None),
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
/// equals one composed from scratch (no leftovers).
pub fn compose() {
    let (w, h) = (640usize, 480usize);
    let m = Metrics::new(w as i32, h as i32, 100);
    let ui = Ui::new();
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
    let wallpaper = comp.pixel(10, 10).unwrap();
    assert_eq!(copied, [(0, 0, w, h)], "the first frame is all of it");
    assert_eq!(comp.pixel(10, 470), comp.pixel(320, 470), "the taskbar");
    assert_ne!(comp.pixel(320, 470), Some(wallpaper));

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
        assert!(fresh.frame(&mut again, &ui, &mut cells, None, &mut out));
        if comp.back() != fresh.back() {
            let at = comp.back().iter().zip(fresh.back()).position(|(a, b)| a != b).unwrap_or(0);
            panic!("step {i}: pixel {},{} differs from a fresh composition", at % w, at / w);
        }
    }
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

    fn row_with(slot: usize, text: &str) -> bool {
        (0..60).any(|row| console::row_text(slot, row).is_some_and(|r| r.contains(text)))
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
        // The first frame: wallpaper and taskbar on the screen, exactly the back buffer.
        wm.step();
        let (w, h) = (fb.width, fb.height);
        for (x, y) in [(5, 5), (w / 2, h / 2), (w - 1, h - 1), (w / 2, h - 20)] {
            assert_eq!(display::desk_pixel(x, y), wm.back_pixel(x, y), "framebuffer at {x},{y}");
        }
        assert_ne!(display::desk_pixel(5, 5), display::desk_pixel(w / 2, h - 20), "the taskbar is not wallpaper");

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
            // Where the title bar was is wallpaper now (no leftovers); the pointer is elsewhere.
            let wallpaper = wm.back_pixel(2, 2);
            assert_eq!(wm.back_pixel((f.title.x + 4) as usize, (f.title.y + 20) as usize), wallpaper);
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
        type_text("n");
        until(&mut wm, "no question", |wm| wm.ui.question.is_none());
        assert!(!wm.quit);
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
}

#[cfg(feature = "qemu-test")]
pub use live::desktop as live_desktop;
