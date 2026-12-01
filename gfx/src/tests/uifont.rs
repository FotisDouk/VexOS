//! The UI font blob: its contents, the parser's checks, and the measured widths the design's
//! layouts rely on.

use super::{Buf, Lcg};
use crate::ui::{Scale, UiText, Weight};
use crate::uifont::{UiFont, UI_FONT_DATA};

fn font() -> UiFont<'static> {
    UiFont::parse(UI_FONT_DATA).expect("the committed UI font parses")
}

#[test]
fn has_every_size_and_weight() {
    let f = font();
    assert_eq!(f.strike_count(), 14);
    for px in [12, 18, 24, 30, 36, 48, 96] {
        for bold in [false, true] {
            let s = f.strike(px, bold).unwrap();
            assert_eq!((s.px(), s.bold()), (px, bold));
            // all of printable ASCII, nothing else
            for ch in 0x20..=0x7Eu8 {
                assert!(s.glyph(ch).is_some(), "{px} px {ch:#x}");
            }
            assert!(s.glyph(0x1F).is_none() && s.glyph(0x7F).is_none() && s.glyph(0xB0).is_none());
            // the caps fit the line box with the baseline the design puts them on
            let line = px * 4 / 3;
            let baseline = (line + s.cap_height() + 1) / 2;
            assert!(baseline - s.cap_height() >= 0 && baseline <= line, "{px}");
        }
    }
    assert_eq!(f.strike(12, false).unwrap().cap_height(), 9);
    assert_eq!(f.strike(13, false).map(|s| s.px()), None);
}

#[test]
fn notice_carries_the_license() {
    let n = font().notice();
    assert!(n.contains("Copyright 2020 The Open Sans Project Authors"));
    assert!(n.contains("SIL Open Font License, Version 1.1"));
    assert!(n.contains("not made by the original authors"));
    // the blob starts with readable text, so `head` on the file shows where it comes from
    assert_eq!(&UI_FONT_DATA[..4], b"VXUF");
}

#[test]
fn strike_for_picks_the_largest_below() {
    let f = font();
    let pick = |pct: u32| f.strike_for(Scale::new(pct).px(12), false).unwrap().px();
    assert_eq!([pick(100), pick(125), pick(150), pick(175), pick(200)], [12, 12, 18, 18, 24]);
    assert_eq!([pick(250), pick(300), pick(350), pick(400), pick(790), pick(800)], [30, 36, 36, 48, 48, 96]);
    assert_eq!(f.strike_for(5, true).unwrap().px(), 12);
}

/// Widths at 100% (pixels), as measured for the design's table in section 1.4.
#[test]
fn measured_widths_at_100() {
    let f = font();
    let t = UiText::new(Some(&f), None, Scale::NORMAL);
    let w = |weight, s: &str| t.width(weight, s.as_bytes());
    assert_eq!(w(Weight::Bold, "Start"), 29);
    assert_eq!(w(Weight::Regular, "Terminal"), 50);
    assert_eq!(w(Weight::Regular, "Task Manager"), 80);
    assert_eq!(w(Weight::Regular, "Leave desktop"), 80);
    assert_eq!(w(Weight::Regular, "Move to desktop"), 92);
    assert_eq!([w(Weight::Regular, "14:05"), w(Weight::Regular, "14:05:09"), w(Weight::Regular, "2:05 PM")], [31, 48, 45]);
    assert_eq!(w(Weight::Regular, "01/12/2026"), 64);
    assert_eq!(w(Weight::Regular, "Type a program, file, folder or command:"), 228);
    assert_eq!(w(Weight::Regular, "No windows on this desktop"), 154);
    // equal-width digits
    let digits: alloc::vec::Vec<i32> = (b'0'..=b'9').map(|d| t.width(Weight::Regular, &[d])).collect();
    assert!(digits.iter().all(|&d| d == 7), "{digits:?}");
}

#[test]
fn damaged_blobs_are_refused_without_panicking() {
    // every truncation
    for len in (0..UI_FONT_DATA.len()).step_by(97).chain([UI_FONT_DATA.len() - 1]) {
        assert!(UiFont::parse(&UI_FONT_DATA[..len]).is_none(), "{len}");
    }
    // random bytes changed: parse may accept or refuse, but drawing must never panic or read
    // outside the blob
    let mut rng = Lcg(7);
    let mut buf = Buf::new(64, 40, 70);
    for _ in 0..300 {
        let mut d = UI_FONT_DATA.to_vec();
        for _ in 0..1 + rng.next() % 8 {
            let at = rng.next() as usize % 2000;
            d[at] = rng.next() as u8;
        }
        if let Some(f) = UiFont::parse(&d) {
            let t = UiText::new(Some(&f), None, Scale::new(rng.range(100, 800) as u32));
            let mut c = buf.canvas();
            t.draw(&mut c, Weight::Bold, rng.range(-20, 60), rng.range(-20, 30), b"Hello, world! ~", 0xFFFFFF);
            t.draw_fit(&mut c, Weight::Regular, 0, 0, rng.range(-5, 80), b"A long title here", 0xFF0000);
        }
    }
    assert!(buf.padding_intact());
    // the wrong magic or version
    let mut d = UI_FONT_DATA.to_vec();
    d[0] = b'X';
    assert!(UiFont::parse(&d).is_none());
    let mut d = UI_FONT_DATA.to_vec();
    d[4] = 2;
    assert!(UiFont::parse(&d).is_none());
}

#[test]
fn glyphs_draw_where_their_metrics_say() {
    let f = font();
    let s = f.strike(12, false).unwrap();
    let mut buf = Buf::new(20, 20, 20);
    let mut c = buf.canvas();
    let adv = s.draw_glyph(&mut c, b'H', 2, 14, 0xFFFFFF);
    assert_eq!(adv, 9);
    let g = s.glyph(b'H').unwrap();
    // the ink box: rows 14 - top .. 14 - top + height, columns 2 + left ..
    let set: alloc::vec::Vec<(usize, usize)> =
        (0..20).flat_map(|y| (0..20).map(move |x| (x, y))).filter(|&(x, y)| buf.v[y * 20 + x] != 0).collect();
    let (xs, ys): (alloc::vec::Vec<usize>, alloc::vec::Vec<usize>) = set.iter().copied().unzip();
    assert_eq!(*ys.iter().min().unwrap() as i32, 14 - g.top);
    assert_eq!(*ys.iter().max().unwrap() as i32, 14 - g.top + g.height - 1);
    assert_eq!(*xs.iter().min().unwrap() as i32, 2 + g.left);
    assert_eq!(*xs.iter().max().unwrap() as i32, 2 + g.left + g.width - 1);
    assert_eq!(g.height, 9);
    // a space draws nothing and advances
    let mut buf = Buf::new(20, 20, 20);
    assert_eq!(s.draw_glyph(&mut buf.canvas(), b' ', 0, 14, 0xFFFFFF), 3);
    assert!(buf.v.iter().all(|&p| p == 0));
}
