//! The chrome: units, colours and the derived shades, text cutting and the fallbacks, and the
//! measures of windows, the taskbar and the Start menu, checked against the design's numbers.

use super::{Buf, Lcg};
use crate::rect::Rect;
use crate::text::Font;
use crate::ui::preset::Preset;
use crate::ui::startmenu::{self, Nav, Row};
use crate::ui::taskbar::{self, Layout};
use crate::ui::window::{self, Button, Chrome, Frame};
use crate::ui::{contrast, lerp, wallpaper, Icon, Scale, UiText, Weight};
use crate::uifont::{UiFont, UI_FONT_DATA};

/// An 8x16 test font: every glyph but 0 and space is a block of rows 2..14, columns 1..7.
pub(super) fn font8x16() -> alloc::vec::Vec<u8> {
    let mut d = alloc::vec![0u8; 256 * 16];
    for ch in 1..256 {
        if ch == 32 {
            continue;
        }
        for r in 2..14 {
            d[ch * 16 + r] = 0b0111_1110;
        }
    }
    d
}

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

#[test]
fn units_round_like_the_display() {
    let s = |p| Scale::new(p);
    assert_eq!([s(100).px(4), s(150).px(1), s(150).px(3), s(200).px(40), s(125).px(16)], [4, 2, 5, 80, 20]);
    assert_eq!(s(150).px(-3), -5);
    assert_eq!((Scale::new(50).percent(), Scale::new(900).percent()), (100, 800));
    // edges, not sizes: adjacent boxes share their edge at any scale
    for p in [100, 125, 150, 175, 333, 800] {
        let a = s(p).rect(10, 0, 4, 0, 7, 3);
        let b = s(p).rect(10, 0, 11, 0, 5, 3);
        assert_eq!(a.right(), b.x as i64, "{p}");
    }
    assert_eq!(Scale::new(800).px(i32::MAX), i32::MAX);
}

/// The classic values of the design's section 1.1.
#[test]
fn derived_shades_match_the_design() {
    let l = Preset::Classic.look();
    let f = l.window.bg;
    assert_eq!(f, 0xC0C0C0);
    assert_eq!([l.hi(f), l.lo(f), l.hover(f), l.pressed(f)], [0xD7D7D7, 0x787878, 0xC5C5C5, 0xA8A8A8]);
    let bar = l.window_active.bg;
    assert_eq!(bar, 0x1C3F94);
    assert_eq!([l.lighten(bar, 40), l.darken(bar, 40)], [0x3F5DA4, 0x18367D]);
    assert_eq!(l.darken(l.button_close.bg, 40), 0x982125);
    assert_eq!(l.menu_dim(), 0x4C4C4C);
    assert_eq!(lerp(0, 0xC0C0C0, 102), 0x4C4C4C);
    // the windowed desktop is black in every preset (D-019): the palette's black
    for p in Preset::ALL {
        let l = p.look();
        assert_eq!(wallpaper::background(&l), l.black, "{}", p.name());
    }
    assert_eq!(wallpaper::background(&l), 0x000000);
    assert_eq!(wallpaper::background(&Preset::Dark.look()), 0x14161A);
}

/// Vex (D-021): vexar.gr's near-black and greys, its purple on the title bars and selections, its
/// link purple as the accent (design 1.1 and 1.2).
#[test]
fn vex_is_vexars_black_and_purple() {
    let l = Preset::Vex.look();
    assert_eq!(Preset::DEFAULT, Preset::Vex);
    assert_eq!((l.black, l.white, l.accent), (0x0C0C0E, 0xFFFFFF, 0xB794FF));
    assert_eq!(wallpaper::background(&l), 0x0C0C0E, "the background is the site's --bg");
    for pair in [l.window_active, l.menu_selected, l.content_selected, l.switcher_selected, l.taskbar_active, l.desktop_selected] {
        assert_eq!(pair, crate::ui::Pair::new(0xFFFFFF, 0x8B47F5), "white on the site's --primary");
    }
    for pair in [l.window, l.window_inactive, l.menu, l.taskbar, l.switcher] {
        assert_eq!(pair, crate::ui::Pair::new(0xDEDEE3, 0x222226), "--text on --surface-2");
    }
    assert_eq!((l.shell, l.content), (crate::ui::Pair::new(0xDEDEE3, 0x0C0C0E), crate::ui::Pair::new(0xDEDEE3, 0x0C0C0E)));
    let f = l.window.bg;
    assert_eq!([l.hi(f), l.lo(f), l.hover(f), l.pressed(f)], [0x747477, 0x1A1A1D, 0x36363A, 0x202023]);
    assert_eq!([l.lighten(l.window_active.bg, 40), l.darken(l.window_active.bg, 40)], [0x9D63F6, 0x783ED1]);
    assert_eq!([l.menu_dim(), l.content_dim()], [0x949498, 0x8B8B8F]);
    // the accent shows on the taskbar and the black background
    assert!(contrast(l.accent, l.taskbar.bg) >= 450 && contrast(l.accent, l.black) >= 450);
}

/// Icon labels and the chosen icon's frame on the black background (design 1.2): at least
/// 4.5:1 in every preset; light's black labels and blue frame become its white.
#[test]
fn icon_labels_on_black() {
    use crate::ui::deskicon;
    let ratio = |a: u32, b: u32| (contrast(a, b) + 5) / 10;
    for (p, want) in Preset::ALL.into_iter().zip([210, 181, 191, 115, 210, 195]) {
        let l = p.look();
        let label = deskicon::label_color(&l);
        assert!(contrast(label, l.black) >= 450 && contrast(deskicon::frame_color(&l), l.black) >= 450, "{}", p.name());
        assert_eq!(ratio(label, l.black), want, "{}", p.name());
    }
    let light = Preset::Light.look();
    assert_eq!(deskicon::label_color(&light), light.white);
    assert_eq!(deskicon::label_color(&Preset::Amber.look()), Preset::Amber.look().desktop.fg, "amber keeps its yellow");
}

/// The wallpaper's four modes (design section 2): where the picture goes, and what is drawn.
#[test]
fn wallpaper_modes() {
    use wallpaper::{place, render, Mode};
    // a 16:9 picture on a 4:3 screen, and a 4:3 one on a 16:9 screen
    assert_eq!(place(Mode::Fill, 1280, 720, 1024, 768), r(-171, 0, 1365, 768));
    assert_eq!(place(Mode::Fit, 1280, 720, 1024, 768), r(0, 96, 1024, 576));
    assert_eq!(place(Mode::Center, 1280, 720, 1024, 768), r(-128, 24, 1280, 720));
    assert_eq!(place(Mode::Tile, 1280, 720, 1024, 768), r(0, 0, 1280, 720));
    assert_eq!(place(Mode::Fill, 1280, 720, 1920, 1080), r(0, 0, 1920, 1080));
    assert_eq!(place(Mode::Fit, 640, 480, 1920, 1080), r(240, 0, 1440, 1080));
    assert_eq!(place(Mode::Fill, 640, 480, 1920, 1080), r(0, -180, 1920, 1440));
    assert_eq!(place(Mode::Center, 64, 40, 1920, 1080), r(928, 520, 64, 40));
    assert_eq!(place(Mode::Fill, 0, 40, 1920, 1080), r(0, 0, 0, 0));
    assert_eq!(place(Mode::Fit, 4096, 1, 1920, 1080), r(0, 539, 1920, 1), "never thinner than a pixel");
    for m in Mode::ALL {
        assert_eq!(Mode::from_name(m.name()), Some(m));
    }
    assert_eq!(Mode::from_name("CENTRE"), Some(Mode::Center));
    assert_eq!(Mode::from_name("stretch"), None);

    // a 4x2 picture: left half red, right half blue
    let (red, blue, bg) = (0xFF0000, 0x0000FF, 0x000000);
    let pic: [u32; 8] = [red, red, blue, blue, red, red, blue, blue];
    let v = crate::View::new(&pic, 4, 2, 4).unwrap();
    let mut out = [7u32; 8 * 8];
    let at = |o: &[u32], x: usize, y: usize| o[y * 8 + x];
    // fit on 8x8: 8x4 in the middle, black above and below
    assert!(render(Mode::Fit, &v, 8, 8, bg, &mut out));
    assert_eq!([at(&out, 0, 0), at(&out, 0, 1), at(&out, 0, 2), at(&out, 7, 5), at(&out, 0, 6)], [bg, bg, red, blue, bg]);
    // fill on 8x8: 16x8, cut to the middle: the red/blue edge stays in the middle
    assert!(render(Mode::Fill, &v, 8, 8, bg, &mut out));
    assert_eq!([at(&out, 0, 0), at(&out, 0, 7), at(&out, 7, 0)], [red, red, blue]);
    assert!(out.iter().all(|&p| p != 7 && p != bg), "fill covers everything");
    // centre: 1:1 in the middle
    assert!(render(Mode::Center, &v, 8, 8, bg, &mut out));
    assert_eq!([at(&out, 2, 3), at(&out, 5, 4), at(&out, 1, 3), at(&out, 2, 5)], [red, blue, bg, bg]);
    // tile: repeated from the top-left corner
    assert!(render(Mode::Tile, &v, 8, 8, bg, &mut out));
    assert_eq!([at(&out, 0, 0), at(&out, 2, 0), at(&out, 4, 3), at(&out, 6, 7)], [red, blue, red, blue]);
    // growing blends neighbours; shrinking averages
    let grey: [u32; 2] = [0x000000, 0xFFFFFF];
    let g = crate::View::new(&grey, 2, 1, 2).unwrap();
    let mut wide = [0u32; 8];
    assert!(render(Mode::Fill, &g, 8, 1, bg, &mut wide));
    assert_eq!((wide[0], wide[7]), (0x000000, 0xFFFFFF), "the ends keep their colour");
    assert!(wide[3] > 0x404040 && wide[3] < 0xC0C0C0 && wide[2] < wide[3] && wide[3] < wide[4], "{wide:x?}");
    let mut one = [0u32; 1];
    assert!(render(Mode::Fit, &g, 1, 1, bg, &mut one));
    assert_eq!(one[0], 0x808080, "two pixels averaged");
    // a buffer too small for the screen is refused and left alone
    let mut small = [5u32; 10];
    assert!(!render(Mode::Fill, &v, 8, 8, bg, &mut small));
    assert!(small.iter().all(|&p| p == 5));
}

/// The contrast table of the design's section 1.2 (ratios x 10, as printed there).
#[test]
fn contrast_matches_the_design() {
    use Preset::*;
    let ratio = |a: u32, b: u32| (contrast(a, b) + 5) / 10;
    let table: [(&str, [u32; 6]); 11] = [
        ("desktop", [55, 181, 117, 115, 133, 195]),
        ("desktop.selected", [96, 102, 87, 115, 133, 49]),
        ("taskbar", [115, 66, 117, 115, 90, 118]),
        ("taskbar.active", [96, 102, 87, 115, 133, 49]),
        ("taskbar.clock", [115, 119, 190, 115, 73, 159]),
        ("switcher", [115, 66, 117, 115, 90, 118]),
        ("window", [115, 66, 190, 115, 90, 118]),
        ("window.inactive", [64, 100, 117, 47, 75, 118]),
        ("content", [210, 100, 190, 115, 210, 146]),
        ("menu", [115, 66, 190, 115, 90, 118]),
        ("button.close", [65, 65, 59, 155, 78, 65]),
    ];
    for (name, want) in table {
        for (k, p) in [Classic, Dark, Light, Amber, Vga, Vex].into_iter().enumerate() {
            let l = p.look();
            let pair = match name {
                "desktop" => l.desktop,
                "desktop.selected" => l.desktop_selected,
                "taskbar" => l.taskbar,
                "taskbar.active" => l.taskbar_active,
                "taskbar.clock" => l.taskbar_clock,
                "switcher" => l.switcher,
                "window" => l.window,
                "window.inactive" => l.window_inactive,
                "content" => l.content,
                "menu" => l.menu,
                _ => l.button_close,
            };
            let got = ratio(pair.fg, pair.bg);
            assert!(got.abs_diff(want[k]) <= 1, "{name} in {}: {got} want {}", p.name(), want[k]);
            assert!(contrast(pair.fg, pair.bg) >= 450, "{name} in {}", p.name());
        }
    }
    // dimmed text at least 3:1, selections and the title bars 4.5:1, in every preset
    for p in Preset::ALL {
        let l = p.look();
        assert!(contrast(l.menu_dim(), l.menu.bg) >= 300, "{}", p.name());
        assert!(contrast(l.content_dim(), l.content.bg) >= 300, "{}", p.name());
        assert!(contrast(taskbar::minimised_title(&l), l.taskbar.bg) >= 300, "{}", p.name());
        for pair in [l.window_active, l.menu_selected, l.content_selected, l.switcher_selected] {
            assert!(contrast(pair.fg, pair.bg) >= 450, "{}", p.name());
        }
    }
}

#[test]
fn no_icon_uses_the_accent() {
    // rule 2: the icons' letters map to theme items only; with an accent no item has, none of the
    // icons draws it
    let mut l = Preset::Classic.look();
    l.accent = 0x123456;
    let icons = [
        Icon::TERMINAL, Icon::FILES, Icon::EDITOR, Icon::HEX, Icon::PAINT, Icon::IMAGE_VIEWER, Icon::DEMO_3D,
        Icon::MODEL_VIEWER, Icon::TASKS, Icon::FOLDER, Icon::TEXT, Icon::VEX, Icon::PICTURE, Icon::MODEL, Icon::RAW,
    ];
    for icon in icons {
        let mut buf = Buf::new(32, 32, 32);
        icon.draw(&mut buf.canvas(), &l, Scale::new(200), 0, 0, 1, false);
        assert!(!buf.v.contains(&0x123456), "{icon:?}");
        assert!(buf.v.iter().any(|&p| p != 0), "{icon:?} draws something");
        for row in icon.map() {
            assert_eq!(row.len(), 16);
            assert!(row.bytes().all(|b| b".oblldpkwst".contains(&b)), "{icon:?}: {row}");
        }
    }
}

#[test]
fn cutting_with_dots() {
    let f = UiFont::parse(UI_FONT_DATA).unwrap();
    let t = UiText::new(Some(&f), None, Scale::NORMAL);
    let title = b"Terminal - /home/a-very-long-folder-name/and-more";
    let full = t.width(Weight::Bold, title);
    let fit = t.fit(Weight::Bold, title, full);
    assert_eq!((fit.len, fit.dots, fit.width), (title.len(), false, full));
    for max in [0, 5, 13, 40, 100, 200, full - 1] {
        let fit = t.fit(Weight::Bold, title, max);
        assert!(fit.width <= max, "{max}");
        if fit.dots {
            assert_eq!(fit.width, t.width(Weight::Bold, &title[..fit.len]) + t.width(Weight::Bold, b"..."));
            assert_ne!(title[..fit.len].last(), Some(&b' '));
            // one more character would not fit
            let more = t.width(Weight::Bold, &title[..fit.len + 1]) + t.width(Weight::Bold, b"...");
            assert!(more > max || title[fit.len] == b' ', "{max}");
        } else {
            assert_eq!(fit.len, 0);
        }
    }
    // the cut is drawn: nothing past the space
    let mut buf = Buf::new(100, 16, 104);
    let w = t.draw_fit(&mut buf.canvas(), Weight::Regular, 0, 0, 60, title, 0xFFFFFF);
    assert!(w <= 60);
    assert!((0..16).all(|y| (60..100).all(|x| buf.v[y * 104 + x] == 0)));
    assert!(buf.padding_intact());
}

#[test]
fn fallbacks() {
    let bios_data = font8x16();
    let bios = Font::new(8, 16, &bios_data).unwrap();
    let f = UiFont::parse(UI_FONT_DATA).unwrap();
    // fallback 2: 8 u per character, the same 16 u line box, bold the same width
    for p in [100, 150, 200] {
        let s = Scale::new(p);
        let t = UiText::fallback(Some(bios), s);
        assert!(!t.has_ui_font());
        assert_eq!(t.width(Weight::Regular, b"01/12/2026"), 10 * s.px(8));
        assert_eq!(t.width(Weight::Bold, b"Start"), 5 * s.px(8));
        assert_eq!(t.line(), s.px(16));
        // no font at all is fallback 2 as well
        assert!(!UiText::new(None, Some(bios), s).has_ui_font());
    }
    // fallback 2 bold: the second strike 1 u to the right
    let t = UiText::fallback(Some(bios), Scale::new(200));
    let mut buf = Buf::new(32, 32, 32);
    t.draw(&mut buf.canvas(), Weight::Bold, 0, 0, b"A", 0xFFFFFF);
    // the test glyph covers columns 1..7 of 8, so at 200% 2..14, and bold adds 2 more
    let row: alloc::vec::Vec<bool> = (0..32).map(|x| buf.v[10 * 32 + x] != 0).collect();
    assert_eq!(row.iter().position(|&b| b), Some(2));
    assert_eq!(row.iter().rposition(|&b| b), Some(15));
    // fallback 1: a character the UI font lacks takes a cell of the 8x16 font
    let t = UiText::new(Some(&f), Some(bios), Scale::NORMAL);
    assert_eq!(t.width(Weight::Regular, &[0x10, 0xB0]), 16);
    let mut buf = Buf::new(16, 16, 16);
    t.draw(&mut buf.canvas(), Weight::Regular, 0, 0, &[0xDB], 0xFFFFFF);
    assert!(buf.v[2 * 16 + 1] != 0 && buf.v[13 * 16 + 6] != 0 && buf.v[16 + 1] == 0);
}

#[test]
fn window_parts_at_100_and_200() {
    for p in [100, 200] {
        let s = Scale::new(p);
        let k = p as i32 / 100;
        let outer = r(10, 20, 648 * k, 432 * k);
        let w = window::parts(outer, s, Frame::Normal);
        assert_eq!(w.bar, r(10 + 4 * k, 20 + 4 * k, 640 * k, 24 * k));
        assert_eq!(w.client, r(10 + 4 * k, 20 + 28 * k, 640 * k, 400 * k), "80x25 cells at {p}%");
        assert_eq!(w.close, r(10 + 644 * k - 28 * k, 20 + 4 * k, 28 * k, 24 * k));
        assert_eq!(w.maximise.right(), w.close.x as i64);
        assert_eq!(w.minimise.right(), w.maximise.x as i64);
        assert_eq!(w.minimise.w, 28 * k);
        assert_eq!(w.icon, r(10 + 8 * k, 20 + 8 * k, 16 * k, 16 * k));
        assert_eq!((w.title.x, w.title.y, w.title.h), (10 + 32 * k, 20 + 8 * k, 16 * k));
        assert_eq!(w.title.right(), w.minimise.x as i64 - 8 * k as i64);
        let m = window::parts(r(0, 0, 1024 * k, 728 * k), s, Frame::Maximised);
        assert_eq!(m.bar, r(0, 0, 1024 * k, 24 * k));
        assert_eq!(m.client, r(0, 24 * k, 1024 * k, 704 * k), "no line under a maximised title bar");
        let sl = window::parts(r(0, 0, 512 * k, 728 * k), s, Frame::SnappedLeft);
        assert_eq!(sl.client.right(), 511 * k as i64);
    }
    // the minimum window still has a title area (72 u at 100%) and never inverted rectangles
    let w = window::parts(r(0, 0, 200, 120), Scale::NORMAL, Frame::Normal);
    assert_eq!(w.title.w, 200 - 8 - 28 - 84 - 8);
    let tiny = window::parts(r(0, 0, 3, 3), Scale::NORMAL, Frame::Normal);
    for part in [tiny.bar, tiny.title, tiny.close, tiny.client, tiny.icon] {
        assert!(part.w >= 0 && part.h >= 0);
    }
}

#[test]
fn window_pixels() {
    let l = Preset::Classic.look();
    let f = UiFont::parse(UI_FONT_DATA).unwrap();
    let t = UiText::new(Some(&f), None, Scale::NORMAL);
    let mut buf = Buf::new(300, 120, 300);
    let chrome = Chrome { title: b"notes.txt - Text Editor", icon: Icon::EDITOR, active: true, frame: Frame::Normal, buttons: [Button::Normal, Button::Hover, Button::Pressed], ring: false, close_only: false };
    let w = window::draw(&mut buf.canvas(), &l, &t, Scale::NORMAL, r(0, 0, 300, 120), &chrome);
    let px = |x: usize, y: usize| buf.v[y * 300 + x];
    // outline, light edge, face, the bar
    assert_eq!([px(0, 50), px(1, 50), px(2, 50), px(3, 50), px(4, 4)], [0, 0xD7D7D7, 0xC0C0C0, 0xC0C0C0, 0x1C3F94]);
    assert_eq!([px(298, 50), px(50, 118)], [0x787878, 0x787878]);
    // maximise hovered (bar lightened 40), close pressed (red darkened 40), minimise plain
    assert_eq!(px(w.maximise.x as usize + 1, w.maximise.y as usize + 1), 0x3F5DA4);
    assert_eq!(px(w.close.x as usize + 1, w.close.y as usize + 1), 0x982125);
    assert_eq!(px(w.minimise.x as usize + 1, w.minimise.y as usize + 1), 0x1C3F94);
    // the close glyph's corner pixels in white, centred: 28x24 -> offset 9, 7
    assert_eq!(px(w.close.x as usize + 9, w.close.y as usize + 7), 0xFFFFFF);
    // title text in white starts at bar x + 28
    let text_cols: alloc::vec::Vec<usize> = (26..200).filter(|&x| (8..24).any(|y| px(x, y) == 0xFFFFFF)).collect();
    assert!(*text_cols.first().unwrap() >= 32);
    // inactive bar colours
    let mut buf2 = Buf::new(300, 120, 300);
    window::draw(&mut buf2.canvas(), &l, &t, Scale::NORMAL, r(0, 0, 300, 120), &Chrome { active: false, ..chrome });
    assert_eq!(buf2.v[4 * 300 + 4], 0x5F5F5F);
}

#[test]
fn taskbar_buttons_shrink_then_scroll() {
    let s = Scale::NORMAL;
    let screen = r(0, 0, 1024, 768);
    let l = Layout::new(screen, s, 0, 0, false, 80);
    assert_eq!(l.bar, r(0, 728, 1024, 40));
    assert_eq!(l.start, r(4, 732, 80, 32));
    assert_eq!(l.sliver, r(1016, 728, 8, 40));
    assert_eq!(l.well, r(1024 - 12 - 96, 732, 96, 32));
    assert_eq!(l.clock, r(1024 - 12 - 88, 732, 80, 32));
    // 24 windows at 1024x768: 30 u each, no scrolling (M1.14)
    let l = Layout::new(screen, s, 24, 0, false, 80);
    assert_eq!((l.button_w, l.scrolls()), (30, false));
    assert_eq!(l.button(0).unwrap().x, 88);
    // 24 at 800x600 fit too (21 u), 26 scroll (M1.17); with the Task View button, 23 fit
    let small = r(0, 0, 800, 600);
    let l = Layout::new(small, s, 24, 0, false, 80);
    assert_eq!((l.button_w, l.scrolls()), (21, false));
    assert!(!Layout::new(small, s, 25, 0, false, 80).scrolls());
    assert!(Layout::new(small, s, 26, 0, false, 80).scrolls());
    assert!(!Layout::new(small, s, 23, 0, true, 80).scrolls());
    assert!(Layout::new(small, s, 24, 0, true, 80).scrolls());
    assert_eq!(Layout::new(small, s, 1, 0, true, 80).button(0).unwrap().x, 124);
    // at 200% everything doubles
    let l2 = Layout::new(r(0, 0, 1600, 1200), Scale::new(200), 24, 0, false, 160);
    assert_eq!((l2.button_w, l2.bar.h, l2.start.w), (42, 80, 160));
    // 1 to 30 windows (and more) on the screens of the criteria: never overlapping, inside the
    // strip, at least 20 u, at most 160 u; when scrolling, the arrows sit at the ends
    for (screen, p) in [(r(0, 0, 1024, 768), 100), (r(0, 0, 800, 600), 100), (r(0, 0, 1920, 1080), 100), (r(0, 0, 3840, 2160), 200), (r(0, 0, 800, 600), 200)] {
        let s = Scale::new(p);
        for tv in [false, true] {
            for n in 1..=62 {
                let l = Layout::new(screen, s, n, usize::MAX, tv, s.px(80));
                assert!(l.button_w >= s.px(20) && l.button_w <= s.px(160), "{screen:?} {n}");
                assert_eq!(l.first + l.shown, n, "scrolled to the end");
                let mut last_right = l.task_view.unwrap_or(l.start).right();
                if let Some(b) = l.back {
                    assert!(b.x as i64 >= last_right + s.px(4) as i64);
                    last_right = b.right();
                }
                for i in l.first..l.first + l.shown {
                    let b = l.button(i).unwrap();
                    assert!(b.x as i64 >= last_right + s.px(4) as i64, "{screen:?} {n} {i}");
                    last_right = b.right();
                }
                assert!(l.button(l.first + l.shown).is_none());
                let end = l.forward.map_or(l.well.x as i64, |f| f.x as i64);
                assert!(last_right + s.px(4) as i64 <= end, "{screen:?} {n}");
                if n <= 24 && screen.w >= 800 && p == 100 && !tv {
                    assert!(!l.scrolls(), "{screen:?} {n}");
                }
                // keeping a button in view
                let last = l.first_showing(0);
                assert_eq!(last, 0);
                let l0 = Layout::new(screen, s, n, 0, tv, s.px(80));
                assert!(Layout::new(screen, s, n, l0.first_showing(n - 1), tv, s.px(80)).button(n - 1).is_some());
            }
        }
    }
}

#[test]
fn clock_width_is_at_least_80_u() {
    let f = UiFont::parse(UI_FONT_DATA).unwrap();
    let t = UiText::new(Some(&f), None, Scale::NORMAL);
    assert_eq!(taskbar::clock_width(&t, Scale::NORMAL, &[b"14:05", b"01/12/2026"]), 80);
    let bios_data = font8x16();
    let fb = UiText::fallback(Font::new(8, 16, &bios_data), Scale::new(200));
    assert_eq!(taskbar::clock_width(&fb, Scale::new(200), &[b"14:05:09", b"01/12/2026"]), 160);
}

#[test]
fn start_menu_measures_and_keys() {
    let rows = &startmenu::M1_ROWS;
    assert_eq!(startmenu::full_height(rows), 388);
    let work = r(0, 0, 1024, 728);
    assert_eq!(startmenu::rect(work, Scale::NORMAL, rows), r(0, 728 - 388, 320, 388));
    assert_eq!(startmenu::rect(r(0, 0, 2048, 1456), Scale::new(200), rows), r(0, 1456 - 776, 640, 776));
    // 400x300 u: the work area is 260 u tall, the menu 252 and cut
    let small = r(0, 0, 400, 260);
    let m = startmenu::rect(small, Scale::NORMAL, rows);
    assert_eq!(m.h, 252);
    // hit tests: the first row starts 4 u in
    let m = startmenu::rect(work, Scale::NORMAL, rows);
    assert_eq!(startmenu::row_at(m, Scale::NORMAL, rows, 0, 100, m.y + 4), Some(0));
    assert_eq!(startmenu::row_at(m, Scale::NORMAL, rows, 0, 100, m.y + 3), None);
    assert_eq!(startmenu::row_at(m, Scale::NORMAL, rows, 0, 100, m.y + 4 + 28 * 6 + 4), None, "a separator");
    assert_eq!(startmenu::row_at(m, Scale::NORMAL, rows, 0, 100, m.y + 4 + 28 * 6 + 8), Some(7));
    // keys
    use Nav::*;
    let nav = |f, k| startmenu::navigate(rows, f, k);
    assert_eq!(nav(None, Down), Some(0));
    assert_eq!(nav(None, Up), Some(14));
    assert_eq!(nav(Some(5), Down), Some(7), "over the separator");
    assert_eq!(nav(Some(14), Down), Some(0), "wraps");
    assert_eq!(nav(Some(0), Up), Some(14));
    assert_eq!((nav(Some(6), Home), nav(Some(6), End)), (Some(0), Some(14)));
    assert_eq!(nav(None, Letter(b't')), Some(0));
    assert_eq!(nav(Some(0), Letter(b'T')), Some(2));
    assert_eq!(nav(Some(2), Letter(b't')), Some(5));
    assert_eq!(nav(Some(5), Letter(b't')), Some(0));
    assert_eq!(nav(Some(0), Letter(b'3')), Some(4), "the 3D Demo row");
    assert_eq!(nav(Some(2), Letter(b'z')), Some(2));
    assert_eq!(nav(Some(2), Letter(b's')), Some(14));
    let disabled = [Row::Separator, Row::Item { lead: startmenu::Lead::None, label: b"x", flyout: false, disabled: true }];
    assert_eq!(startmenu::navigate(&disabled, None, Down), None);
    // a cut menu scrolls to show the focused row
    let ms = startmenu::rect(small, Scale::NORMAL, rows);
    let first = startmenu::first_showing(ms, Scale::NORMAL, rows, 0, 14);
    assert!(first > 0);
    let mut seen = false;
    for y in ms.y..ms.y + ms.h {
        seen |= startmenu::row_at(ms, Scale::NORMAL, rows, first, 50, y) == Some(14);
    }
    assert!(seen);
}

#[test]
fn drawing_never_panics_or_spills() {
    let f = UiFont::parse(UI_FONT_DATA).unwrap();
    let bios_data = font8x16();
    let bios = Font::new(8, 16, &bios_data);
    let mut rng = Lcg(99);
    let mut buf = Buf::new(90, 70, 97);
    for _ in 0..3000 {
        let s = Scale::new(rng.range(100, 800) as u32);
        let t = if rng.next() % 4 == 0 { UiText::fallback(bios, s) } else { UiText::new(Some(&f), bios, s) };
        let l = Preset::ALL[rng.next() as usize % Preset::ALL.len()].look();
        let rect = r(rng.wild(200), rng.wild(200), rng.wild(300), rng.wild(300));
        let mut c = buf.canvas();
        let frame = [Frame::Normal, Frame::Maximised, Frame::SnappedLeft, Frame::SnappedRight][rng.next() as usize % 4];
        let chrome = Chrome { title: b"A title \xB0 long", icon: Icon::TERMINAL, active: rng.next() % 2 == 0, frame, buttons: [Button::Hover; 3], ring: true, close_only: false };
        window::draw(&mut c, &l, &t, s, rect, &chrome);
        crate::ui::shadow(&mut c, &l, s, rect);
        let n = rng.range(0, 40) as usize;
        let tl = Layout::new(rect, s, n, rng.next() as usize, rng.next() % 2 == 0, rng.wild(200));
        let entries = [taskbar::Entry { title: b"x", icon: Icon::FILES, state: taskbar::State::Active, hover: false, pressed: false }; 40];
        taskbar::draw(&mut c, &l, &t, s, &tl, &taskbar::Bar { entries: &entries[..n], start_open: true, start_hover: false, start_focus: true, clock: &[b"14:05", b"01/12/2026"], jobs: None });
        let m = startmenu::rect(rect, s, &startmenu::M1_ROWS);
        startmenu::draw(&mut c, &l, &t, s, m, &startmenu::M1_ROWS, rng.next() as usize % 15, Some(3));
        wallpaper::draw(&mut c, &l, r(rng.wild(100), rng.wild(100), rng.range(0, 400), rng.range(0, 400)));
        let (pw, ph) = (rng.range(1, 9) as usize, rng.range(1, 9) as usize);
        let pic = [0x123456u32; 81];
        let v = crate::View::new(&pic, pw, ph, pw).unwrap();
        let (sw, sh) = (rng.range(0, 40) as usize, rng.range(0, 40) as usize);
        let mut screen = alloc::vec![0u32; sw * sh];
        let mode = wallpaper::Mode::ALL[rng.next() as usize % 4];
        assert!(wallpaper::render(mode, &v, sw, sh, 0, &mut screen));
        assert!(mode != wallpaper::Mode::Fill || screen.iter().all(|&p| p == 0x123456), "fill covers all");
    }
    assert!(buf.padding_intact());
}

#[test]
fn popup_menu_measures_and_keys() {
    use crate::ui::menu::{self, Entry};
    let data = UI_FONT_DATA;
    let font = UiFont::parse(data).unwrap();
    let t = UiText::new(Some(&font), None, Scale::NORMAL);
    let rows = [
        Entry::Item { label: b"Restore", key: b'r', hint: b"Alt+X", disabled: true },
        Entry::Item { label: b"Move", key: b'm', hint: b"", disabled: false },
        Entry::Separator,
        Entry::Item { label: b"Close", key: b'c', hint: b"Alt+Q", disabled: false },
    ];
    let (w, h) = menu::size(&t, Scale::NORMAL, &rows);
    assert_eq!((w, h), (200, 8 + 24 * 3 + 8), "at least 200 u; 24 u rows, 8 u separators");
    let fallback = UiText::fallback(None, Scale::NORMAL);
    assert_eq!(menu::size(&fallback, Scale::NORMAL, &rows).0, 240, "240 u in the 8x16 font");
    assert_eq!(menu::size(&t, Scale::new(200), &rows), (400, 2 * h));
    assert_eq!(menu::step(&rows, Some(1), true), Some(3), "down skips the separator");
    assert_eq!(menu::step(&rows, Some(3), true), Some(1), "and the disabled row, wrapping");
    assert_eq!(menu::by_key(&rows, b'C'), Some(3));
    assert_eq!(menu::by_key(&rows, b'r'), None, "a disabled row has no key");
    let m = menu::place(r(0, 0, 1024, 768), 1000, 700, w, h);
    assert!(m.right() <= 1024 && m.bottom() <= 768 && m.x == 800, "flipped to stay on the screen: {m:?}");
    assert_eq!(menu::row_at(r(10, 10, w, h), Scale::NORMAL, &rows, 20, 10 + 4 + 24 + 5), Some(1));
    let mut buf = Buf::new(260, 120, 260);
    menu::draw(&mut buf.canvas(), &Preset::Classic.look(), &t, Scale::NORMAL, r(0, 0, w, h), &rows, Some(1));
    assert!(buf.padding_intact());
}

#[test]
fn alt_tab_cards() {
    use crate::ui::switcher::Layout;
    let work = r(0, 0, 1024, 728);
    let l = Layout::new(work, Scale::NORMAL, 3, 1);
    assert!(l.big);
    assert_eq!((l.panel.w, l.card(0).unwrap().w, l.card(0).unwrap().h), (32 + 3 * 128 + 2 * 8, 128, 96));
    assert_eq!(l.panel.x, (1024 - l.panel.w) / 2, "centred");
    assert_eq!(l.panel.y + l.panel.h / 2, 728 * 40 / 100, "its middle at 40% of the work area");
    assert_eq!(l.card_at(l.card(2).unwrap().x + 1, l.card(2).unwrap().y + 1), Some(2));
    // 7 per row at 1024: past 3 rows (22 windows) the cards get small and the panel scrolls
    let many = Layout::new(work, Scale::NORMAL, 60, 59);
    assert!(!many.big && many.rows == 3);
    assert!(many.card(59).is_some() && many.card(0).is_none(), "the chosen card is in view");
}

#[test]
fn question_dialog_and_desktop_icons() {
    use crate::ui::{deskicon, dialog};
    let font = UiFont::parse(UI_FONT_DATA).unwrap();
    let t = UiText::new(Some(&font), None, Scale::NORMAL);
    let d = dialog::Layout::new(r(0, 0, 1024, 728), Scale::NORMAL, &t);
    assert_eq!((d.outer.w, d.outer.h, d.yes.h, d.no.w), (360, 144, 28, 80));
    assert_eq!(d.no.right(), d.client.right() - 16, "No 16 u from the right");
    assert_eq!(d.yes.right(), d.no.x as i64 - 8, "Yes 8 u before it");
    assert_eq!(d.no.y, d.client.y + 68);
    let lines = dialog::wrap(&t, b"Close 24 windows and leave? (y/n)", 272);
    assert_eq!(lines[0], (0, 33), "fits on one line");
    let lines = dialog::wrap(&t, b"one two three four five six seven eight nine ten eleven twelve", 120);
    assert!(lines[1].1 > lines[1].0 && lines[0].1 <= lines[1].0, "{lines:?}");
    // fits: all of it in three lines, in the UI font and in fallback 2 (8 u a character)
    let fb = UiText::fallback(None, Scale::NORMAL);
    let q = b"notes.txt and 1 more have unsaved changes. Leave anyway? (y/n)";
    assert!(dialog::fits(&t, Scale::NORMAL, q) && dialog::fits(&fb, Scale::NORMAL, q));
    let long = [b'x'; 120];
    assert!(dialog::fits(&fb, Scale::NORMAL, &long[..102]) && !dialog::fits(&fb, Scale::NORMAL, &long[..103]), "3 x 34");
    assert!(dialog::fits(&t, Scale::new(200), q), "the same at 200%");

    assert_eq!(deskicon::grid(r(0, 0, 1024, 728), Scale::NORMAL), (10, 7));
    assert_eq!(deskicon::grid(r(0, 0, 800, 560), Scale::NORMAL), (8, 5));
    assert_eq!(deskicon::grid(r(0, 0, 800, 520), Scale::new(200)), (4, 2), "400x300 u");
    assert_eq!(deskicon::cell(r(0, 0, 1024, 728), Scale::NORMAL, 1, 2), r(112, 208, 96, 96));
    assert_eq!(deskicon::cell_at(r(0, 0, 1024, 728), Scale::NORMAL, 112, 207), Some((1, 1)));
    assert_eq!(deskicon::cell_at(r(0, 0, 1024, 728), Scale::NORMAL, 10, 10), None);
    let (a, b) = deskicon::split_label(&t, Scale::NORMAL, b"a-rather-long-file-name.txt");
    assert!(a > 0 && a == b && t.width(Weight::Regular, &b"a-rather-long-file-name.txt"[..a]) <= 88);
    assert_eq!(deskicon::split_label(&t, Scale::NORMAL, b"notes.txt"), (9, 9));
}

#[test]
fn task_view_layout_matches_the_design() {
    use crate::ui::taskview::{Layout, Params};
    let p = |screen: (i32, i32), desktops, windows| Params { screen, desktops, windows, first_tile: 0, first_row: 0 };
    // 1024x768 at 100%: tiles 128 x 96, the divider at 160, the grid 536 u tall
    let work = r(0, 0, 1024, 728);
    let l = Layout::new(work, Scale::NORMAL, p((1024, 768), 1, 0));
    assert_eq!((l.tiles, l.tile_size()), (2, (128, 96)), "one desktop and the New tile");
    assert_eq!(l.tile(0).unwrap().y, 16);
    assert_eq!(l.divider.y, 160);
    assert_eq!(l.grid.y, 176);
    assert_eq!(l.grid.h, 536);
    let (t0, t1) = (l.tile(0).unwrap(), l.tile(1).unwrap());
    assert_eq!((t0.x, t1.x - t0.right() as i32), (1024 / 2 - 136, 16), "centred, 16 u apart");
    assert_eq!(l.tile_chip(0).unwrap().h, 24);
    assert_eq!(l.tile_chip(0).unwrap().y, 16 + 96 + 8);
    // the grid: 1, 4, 12 and 30 windows (the design's examples)
    let grid = |work: Rect, screen, windows| {
        let l = Layout::new(work, Scale::NORMAL, p(screen, 1, windows));
        (l.cols, l.picture_size().0, l.shown_rows >= l.rows)
    };
    assert_eq!(grid(work, (1024, 768), 1), (1, 320, true));
    assert_eq!(grid(work, (1024, 768), 4), (3, 309, true));
    assert_eq!(grid(work, (1024, 768), 12), (5, 179, true));
    assert_eq!(grid(work, (1024, 768), 30), (8, 106, true));
    assert_eq!(grid(r(0, 0, 800, 560), (800, 600), 30), (9, 67, true));
    // 1920x1080: 30 windows never need the smallest cards
    let big = Layout::new(r(0, 0, 1920, 1040), Scale::NORMAL, p((1920, 1080), 3, 30));
    assert!(big.picture_size().0 > 106 && big.shown_rows >= big.rows);
    // nothing overlaps and everything is inside the work area, for 0 to 62 windows and 1 to 8 desktops
    for (work, screen) in [(r(0, 0, 1024, 728), (1024, 768)), (r(0, 0, 800, 560), (800, 600)), (r(0, 0, 1920, 1040), (1920, 1080)), (r(0, 0, 800, 520), (800, 600))] {
        for scale in [100, 200] {
            let s = Scale::new(scale);
            if work.h * 100 / (scale as i32) < 260 {
                continue;
            }
            for desktops in 1..=8 {
                for windows in [0usize, 1, 2, 5, 12, 30, 62] {
                    let l = Layout::new(work, s, p(screen, desktops, windows));
                    let mut seen: alloc::vec::Vec<Rect> = alloc::vec::Vec::new();
                    for i in 0..l.tiles {
                        if let Some(t) = l.tile(i) {
                            assert!(work.contains_rect(&t), "tile {i} of {desktops} at {work:?}/{scale}: {t:?}");
                            seen.push(t);
                        }
                    }
                    for i in 0..l.count {
                        if let Some(c) = l.card(i) {
                            assert!(work.contains_rect(&c), "card {i} of {windows} at {work:?}/{scale}: {c:?}");
                            assert!(l.picture(i).unwrap().bottom() <= l.caption(i).unwrap().y as i64 + 1);
                            seen.push(c);
                        }
                    }
                    for (a, ra) in seen.iter().enumerate() {
                        for rb in &seen[a + 1..] {
                            assert!(!ra.overlaps(rb), "{ra:?} overlaps {rb:?} ({desktops} desktops, {windows} windows, {work:?}/{scale})");
                        }
                    }
                    let shown = (0..l.count).filter(|&i| l.card(i).is_some()).count();
                    assert!(windows == 0 || shown >= 1);
                }
            }
        }
    }
    // 400x300 u with 8 desktops: the strip scrolls, the grid scrolls by rows and keeps the chosen card in view
    let small = Layout::new(r(0, 0, 400, 260), Scale::NORMAL, p((400, 300), 8, 30));
    assert!(small.back.is_some() && small.shown_tiles < small.tiles, "{small:?}");
    assert!(small.shown_rows < small.rows);
    let last = Layout::new(r(0, 0, 400, 260), Scale::NORMAL, Params { first_row: small.first_row_showing(29), first_tile: small.first_tile_showing(7), ..p((400, 300), 8, 30) });
    assert!(last.card(29).is_some() && last.tile(7).is_some());
    // hit tests agree with the rectangles
    let l = Layout::new(work, Scale::NORMAL, p((1024, 768), 3, 6));
    let c = l.card(4).unwrap();
    assert_eq!(l.card_at(c.x + 3, c.y + 3), Some(4));
    assert_eq!(l.tile_at(l.tile(3).unwrap().x + 2, 30), Some(3), "the New tile");
    assert_eq!(l.tile_at(l.tile(1).unwrap().x + 2, l.tile_chip(1).unwrap().y + 2), Some(1), "the chip counts");
    assert_eq!(l.tile_at(2, 2), None);
}

#[test]
fn task_view_is_drawn_dimmed_with_chips() {
    use crate::canvas::View;
    use crate::ui::taskview::{self, CardView, Content, Layout, Params, TileView, TileWin};
    let look = Preset::Classic.look();
    let font = UiFont::parse(UI_FONT_DATA).unwrap();
    let t = UiText::new(Some(&font), None, Scale::NORMAL);
    let work = r(0, 0, 640, 440);
    let l = Layout::new(work, Scale::NORMAL, Params { screen: (640, 480), desktops: 2, windows: 2, first_tile: 0, first_row: 0 });
    let (tw, th) = l.tile_size();
    let (pw, ph) = l.picture_size();
    let tile_px = alloc::vec![0x123456u32; (tw * th) as usize];
    let wins = [TileWin { rect: r(320, 240, 320, 240), active: true, bar: 24 }];
    let card_px = alloc::vec![0xAB00CDu32; (pw * ph) as usize];
    let tiles = [
        TileView { label: b"Desktop 1", short: b"1", current: true, viewed: true, focused: false, drop: false, count: 2, wall: View::new(&tile_px, tw as usize, th as usize, tw as usize), windows: &wins },
        TileView { label: b"Desktop 2", short: b"2", current: false, viewed: false, focused: false, drop: false, count: 0, wall: None, windows: &[] },
    ];
    let card = |title: &'static [u8], sel, pic| CardView { title, icon: Icon::TERMINAL, minimised: false, pic, selected: sel, close: sel, close_hover: false, lifted: false };
    let cards = [card(b"Terminal", true, View::new(&card_px, pw as usize, ph as usize, pw as usize)), card(b"Files", false, None)];
    let mut buf = Buf::new(640, 440, 640);
    buf.canvas().fill_rect(work, 0xFFFFFF);
    taskview::draw(&mut buf.canvas(), &look, &t, Scale::NORMAL, &l, &Content { screen: (640, 480), tiles: &tiles, new_focused: false, new_drop: false, cards: &cards });
    assert!(buf.padding_intact());
    let at = |x: i32, y: i32| buf.v[y as usize * 640 + x as usize];
    // the dim: white darkened by 160/256 toward the palette's black
    assert_eq!(at(3, 3), look.darken(0xFFFFFF, 160), "the dimmed screen");
    // a tile's wallpaper and, scaled from the screen, its window; a card's picture
    let (t0, p0) = (l.tile(0).unwrap(), l.picture(0).unwrap());
    assert_eq!(at(t0.x + 3, t0.y + 3), 0x123456);
    assert_eq!(at(t0.x + t0.w * 3 / 4, t0.y + t0.h * 3 / 4), look.shell.bg, "the window in the tile's lower right");
    assert_eq!(at(t0.x + t0.w * 3 / 4, t0.y + t0.h / 2 + 1), look.window_active.bg, "and its title bar");
    let t1 = l.tile(1).unwrap();
    assert_eq!(at(t1.x + 3, t1.y + 3), look.black, "no wallpaper picture: black");
    assert_eq!(at(p0.x + p0.w / 2, p0.y + p0.h / 2), 0xAB00CD);
    // the outlines are lighter than window.border, so a black tile and a dark card have an edge
    assert_eq!(at(t1.x, t1.y + t1.h / 2), taskview::outline(&look), "an empty desktop's tile");
    let p1 = l.picture(1).unwrap();
    assert_eq!(at(p1.x, p1.y + p1.h / 2), taskview::outline(&look), "a card's picture");
    // the chips are on the switcher face, and the current desktop's is the selected one
    let chip = l.tile_chip(0).unwrap();
    assert_eq!(at(chip.x + chip.w / 2, chip.y + 1), look.switcher_selected.bg);
    let chip1 = l.tile_chip(1).unwrap();
    assert_eq!(at(chip1.x + chip1.w / 2, chip1.y + 1), look.switcher.bg);
    // the close button of the selected card is on the card's picture
    let x = l.close(0).unwrap();
    assert_eq!(at(x.x + 1, x.y + 1), look.button_close.bg);
    // no text straight on the dim: the divider is a switcher line
    assert_eq!(at(l.divider.x + 4, l.divider.y), look.switcher.bg);
}

#[test]
fn task_view_outlines_show_on_a_black_desktop() {
    use crate::ui::taskview::{outline, DIM};
    for p in Preset::ALL {
        let look = p.look();
        // with no wallpaper picture the desktop, and a tile, is the palette's black; the view
        // dims it further
        for under in [look.black, look.darken(look.black, DIM)] {
            assert!(contrast(outline(&look), under) >= 300, "{p:?}: {:06x} on {under:06x}", outline(&look));
        }
    }
}

#[test]
fn tray_jobs_item_and_toasts() {
    use crate::ui::toast;
    for pct in [100, 200] {
        let s = Scale::new(pct);
        let screen = r(0, 0, 1024 * pct as i32 / 100, 768 * pct as i32 / 100);
        let plain = Layout::new(screen, s, 3, 0, true, s.px(80));
        assert!(plain.jobs.is_empty(), "no jobs item unless asked");
        let jw = s.px(16) + s.px(14);
        let l = Layout::with_tray(screen, s, 3, 0, true, s.px(80), jw);
        // the well grows by the item and a gap; the clock stays where it was, at the right
        assert_eq!(l.well.w, plain.well.w + jw + s.px(8));
        assert_eq!((l.clock, l.well.right()), (plain.clock, plain.well.right()));
        assert_eq!((l.jobs.x, l.jobs.w, l.jobs.h), (l.well.x + s.px(8), jw, l.well.h));
        assert!(l.jobs.right() + s.px(8) as i64 <= l.clock.x as i64);
        // the buttons give way to the bigger tray
        assert!(l.button_w <= plain.button_w);
    }
    // toasts: 280 x 56 u, 8 u from the right edge and above the taskbar, stacked 8 u apart
    let s = Scale::NORMAL;
    let work = r(0, 0, 1024, 728);
    assert_eq!(toast::rect(work, s, 0), r(1024 - 8 - 280, 728 - 8 - 56, 280, 56));
    assert_eq!(toast::rect(work, s, 2).y, 728 - 8 - 56 - 2 * 64);
    assert_eq!(toast::at_point(work, s, 3, 1000, 700), Some(0));
    assert_eq!(toast::at_point(work, s, 1, 1000, 640), None);
    let b = toast::bounds(work, s, 3);
    assert!(b.contains_rect(&toast::rect(work, s, 2)) && b.contains_rect(&toast::rect(work, s, 0)));
}
