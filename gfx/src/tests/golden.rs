//! Regression guards: whole scenes composed from every kind of operation, checked by CRC-32. The
//! exact-pixel tests in `canvas` and `text` are the real specification; these only notice when
//! some later change moves a pixel anywhere.

use super::text::font4x6;
use super::{crc32, Lcg};
use crate::text::{text, text_bold};
use crate::{Bitmap, Font, Rect};

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

/// A small window-like picture: title bar, body, buttons, text, a gradient and a shadow.
fn scene_window(w: usize, h: usize) -> Bitmap {
    let font_data = font4x6();
    let font = Font::new(4, 6, &font_data).unwrap();
    let mut bmp = Bitmap::try_new(w, h, 0x203040).unwrap();
    let (wi, hi) = (w as i32, h as i32);
    let mut c = bmp.canvas();
    // a vertical gradient wallpaper
    for y in 0..hi {
        let v = (y * 255 / (hi - 1)) as u32;
        c.hline(0, y, wi, v << 8 | 0x40);
    }
    // a translucent shadow, then the window
    c.blend_rect(r(10, 10, wi - 14, hi - 14), 0x000000, 100);
    c.rounded_rect(r(6, 6, wi - 14, hi - 14), 6, 0xD0D0D0);
    c.rounded_rect_outline(r(6, 6, wi - 14, hi - 14), 6, 1, 0x101010);
    c.fill_rect(r(8, 8, wi - 18, 9), 0x2040A0);
    text_bold(&mut c, &font, 10, 9, b"AB.AB", 5, 7, 0xFFFFFF, None);
    c.rect_outline(r(14, 22, 30, 18), 2, 0x802020);
    c.line(14, 22, 43, 39, 0xFFFF00);
    c.line(43, 22, 14, 39, 0x00FFFF);
    c.line(-20, hi / 2, wi + 20, hi / 2 + 7, 0x00FF00);
    text(&mut c, &font, 50, 24, b"ABAB.", 4, 6, 0x000000, Some(0xE8E8E8));
    text(&mut c, &font, 50, 34, b"AB", 9, 13, 0x0000A0, None);
    bmp
}

#[test]
fn golden_window_scene() {
    let bmp = scene_window(96, 64);
    // spot checks that the scene drew what it should
    let v = bmp.view();
    assert_eq!(v.pixel(2, 0), Some(0x000040)); // the gradient's first row: v = 0
    assert_eq!(v.pixel(60, 12), Some(0x2040A0)); // the title bar
    assert_eq!(v.pixel(80, 50), Some(0xD0D0D0)); // the window body
    // the shadow below the window: the gradient row 58 is 0x00EA40 (58 * 255 / 63 = 234), blended
    // with black at alpha 100: g = (234 * 155 + 127) / 255 = 142 = 0x8E, b = (64 * 155 + 127) / 255 = 39
    assert_eq!(v.pixel(90, 58), Some(0x008E27));
    
    assert_eq!(crc32(bmp.pixels()), GOLDEN_WINDOW);
}

/// A compositor-like scene: a back buffer, several sources blitted and scaled onto it.
fn scene_composite() -> Bitmap {
    let mut rng = Lcg(2025);
    let mut tile = Bitmap::try_new(16, 12, 0).unwrap();
    {
        let mut c = tile.canvas();
        for y in 0..12 {
            for x in 0..16 {
                c.set_pixel(x, y, ((x * 16) as u32) << 16 | ((y * 21) as u32) << 8 | ((x ^ y) as u32 * 9));
            }
        }
        c.rect_outline(r(0, 0, 16, 12), 1, 0xFFFFFF);
        c.line(0, 0, 15, 11, 0x000000);
    }
    let mut back = Bitmap::try_new(120, 80, 0x101010).unwrap();
    let tv = tile.view();
    let mut c = back.canvas();
    for _ in 0..12 {
        let (x, y) = (rng.range(-10, 115), rng.range(-10, 75));
        match rng.next() % 3 {
            0 => c.blit(&tv, r(rng.range(0, 6), rng.range(0, 6), rng.range(1, 16), rng.range(1, 12)), x, y),
            1 => c.blit_scaled(&tv, r(0, 0, 16, 12), r(x, y, rng.range(5, 40), rng.range(5, 30))),
            _ => c.blit_scaled(&tv, r(4, 3, 8, 6), r(x, y, rng.range(5, 24), rng.range(5, 20))),
        }
    }
    c.blend_rect(r(30, 20, 60, 40), 0xFF8000, 90);
    c.rounded_rect(r(40, 30, 40, 20), 8, 0x4060C0);
    bmp_text(&mut c);
    back
}

fn bmp_text(c: &mut crate::Canvas) {
    let font_data = font4x6();
    let font = Font::new(4, 6, &font_data).unwrap();
    text(c, &font, 42, 36, b"AB.BA", 7, 8, 0xFFFFFF, None);
}

#[test]
fn golden_composite_scene() {
    let bmp = scene_composite();
    assert_eq!(crc32(bmp.pixels()), GOLDEN_COMPOSITE);
}

const GOLDEN_WINDOW: u32 = 0xFE6A5F6A;
const GOLDEN_COMPOSITE: u32 = 0x25A1E845;
