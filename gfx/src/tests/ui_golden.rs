//! A whole desktop drawn with the chrome (wallpaper, two windows, the Start menu, the taskbar) in
//! every preset, checked by CRC-32, like `golden`. The exact measures are tested in `ui`; this
//! notices any pixel that moves.
//!
//! `GFX_SHOTS=<folder> cargo test ui_golden -- --nocapture` also writes the scenes as BMPs at
//! 1024x768 (100%) and 2048x1536 (200%), for looking at. Set `GFX_BIOS_FONT=<file>` to a 4096-byte
//! 8x16 font (the video BIOS's) to draw the fallback characters with it; without it they come
//! from the test font.

use super::crc32;
use super::g3d_golden::bmp_bytes;
use super::ui::font8x16;
use crate::rect::Rect;
use crate::text::Font;
use crate::ui::preset::Preset;
use crate::ui::taskbar::{self, Entry, Layout, State};
use crate::ui::window::{self, Button, Chrome, Frame};
use crate::ui::{shadow, startmenu, wallpaper, Icon, Look, Scale, UiText};
use crate::uifont::{UiFont, UI_FONT_DATA};
use crate::Bitmap;

/// A text window's client: a few rows of 8x16 cells in the shell's colours.
fn client(bmp: &mut Bitmap, look: &Look, bios: &Font, r: Rect, lines: &[&[u8]], s: Scale) {
    let mut c = bmp.canvas();
    c.fill_rect(r, look.shell.bg);
    for (i, line) in lines.iter().enumerate() {
        crate::text::text(&mut c, bios, r.x, r.y + s.px(16) * i as i32, line, s.px(8), s.px(16), look.shell.fg, None);
    }
}

fn scene(preset: Preset, s: Scale, w: usize, h: usize, bios: Font) -> Bitmap {
    let look = preset.look();
    let font = UiFont::parse(UI_FONT_DATA).unwrap();
    let text = UiText::new(Some(&font), Some(bios), s);
    let mut bmp = Bitmap::try_new(w, h, 0).unwrap();
    let screen = Rect::new(0, 0, w as i32, h as i32);
    let clock: [&[u8]; 2] = [b"14:05", b"01/12/2026"];
    let bar = Layout::new(screen, s, 5, 0, false, taskbar::clock_width(&text, s, &clock));
    let work = Rect::new(0, 0, w as i32, bar.bar.y);
    wallpaper::draw(&mut bmp.canvas(), &look, work);

    // an inactive terminal behind, an active editor in front
    let back = s.rect(0, 0, 344, 64, 648, 432);
    let front = s.rect(0, 0, 392, 200, 520, 336);
    for (outer, chrome, lines) in [
        (
            back,
            Chrome { title: b"Terminal - /home/a-very-long-folder-name/and-more", icon: Icon::TERMINAL, active: false, frame: Frame::Normal, buttons: [Button::Normal; 3], ring: false, close_only: false },
            &[&b"/desktop> ls"[..], b"notes.txt  colors.bmp  hello.vex", b"/desktop> "][..],
        ),
        (
            front,
            Chrome { title: b"notes.txt * - Text Editor", icon: Icon::EDITOR, active: true, frame: Frame::Normal, buttons: [Button::Normal, Button::Normal, Button::Hover], ring: false, close_only: false },
            &[&b"Client areas keep the 8x16 cell grid:"[..], b"terminals, editors, view, Files list."][..],
        ),
    ] {
        shadow(&mut bmp.canvas(), &look, s, outer);
        let parts = window::draw(&mut bmp.canvas(), &look, &text, s, outer, &chrome);
        client(&mut bmp, &look, &bios, parts.client, lines, s);
    }

    let rows = &startmenu::M1_ROWS;
    let menu = startmenu::rect(work, s, rows);
    startmenu::draw(&mut bmp.canvas(), &look, &text, s, menu, rows, 0, Some(2));

    let entries = [
        Entry { title: b"Terminal - /home/a-very-long-folder-name", icon: Icon::TERMINAL, state: State::Normal, hover: false, pressed: false },
        Entry { title: b"notes.txt * - Text Editor", icon: Icon::EDITOR, state: State::Active, hover: false, pressed: false },
        Entry { title: b"Files - /pictures", icon: Icon::FILES, state: State::Minimised, hover: false, pressed: false },
        Entry { title: b"Paint", icon: Icon::PAINT, state: State::Normal, hover: true, pressed: false },
        Entry { title: b"Task Manager", icon: Icon::TASKS, state: State::Normal, hover: false, pressed: false },
    ];
    let b = taskbar::Bar { entries: &entries, start_open: true, start_hover: false, start_focus: false, clock: &clock, jobs: None };
    taskbar::draw(&mut bmp.canvas(), &look, &text, s, &bar, &b);
    bmp
}

#[test]
fn golden_desktops() {
    let data = font8x16();
    let bios = Font::new(8, 16, &data).unwrap();
    if let Some(dir) = std::env::var_os("GFX_SHOTS") {
        let real = std::env::var_os("GFX_BIOS_FONT").and_then(|p| std::fs::read(p).ok());
        let bios = real.as_deref().and_then(|d| Font::new(8, 16, d)).unwrap_or(bios);
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for p in Preset::ALL {
            for (pct, w, h) in [(100, 1024, 768), (200, 2048, 1536)] {
                let bmp = scene(p, Scale::new(pct), w, h, bios);
                let path = dir.join(format!("chrome-{}-{pct}.bmp", p.name()));
                std::fs::write(&path, bmp_bytes(bmp.pixels(), w, h)).unwrap();
                std::println!("wrote {}", path.display());
            }
        }
    }
    let got: alloc::vec::Vec<u32> = Preset::ALL.iter().map(|&p| crc32(scene(p, Scale::NORMAL, 640, 480, bios).pixels())).collect();
    let at_150 = crc32(scene(Preset::Classic, Scale::new(150), 960, 720, bios).pixels());
    assert_eq!((got, at_150), (GOLDEN.to_vec(), GOLDEN_150), "a chrome pixel moved; look at GFX_SHOTS before updating");
}

const GOLDEN: [u32; 6] = [0xAD096B07, 0x25ACD07B, 0xF1847B13, 0x4E726C73, 0xEBD62716, 0x4E45C9ED];
const GOLDEN_150: u32 = 0xD17A2F87;
