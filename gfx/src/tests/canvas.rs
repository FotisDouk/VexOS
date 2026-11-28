use super::{assert_art, Buf, Lcg, B, G, R, SENTINEL, W};
use crate::canvas::blend;
use crate::{Bitmap, Canvas, Rect, View};

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

/// A source picture from rows of colours (all rows the same length).
fn source(rows: &[&[u32]]) -> alloc::vec::Vec<u32> {
    rows.iter().flat_map(|r| r.iter().copied()).collect()
}

#[test]
fn canvas_new_validates() {
    let mut px = [0u32; 10];
    assert!(Canvas::new(&mut px, 5, 2, 5).is_some());
    assert!(Canvas::new(&mut px, 5, 2, 6).is_none()); // needs 1*6 + 5 = 11
    assert!(Canvas::new(&mut px, 4, 2, 6).is_some()); // needs 10
    assert!(Canvas::new(&mut px, 4, 2, 3).is_none()); // pitch < width
    assert!(Canvas::new(&mut px, 11, 1, 11).is_none());
    assert!(Canvas::new(&mut px, 0, 0, 0).is_some());
    assert!(Canvas::new(&mut px, 0, 100, 0).is_some());
    assert!(Canvas::new(&mut px, 100, 0, 100).is_some());
    assert!(Canvas::new(&mut px, usize::MAX, 0, usize::MAX).is_none());
    assert!(Canvas::new(&mut px, 1, usize::MAX, 1).is_none());
    assert!(Canvas::new(&mut px, 2, 2, usize::MAX).is_none()); // overflow in the length
    let mut empty: [u32; 0] = [];
    assert!(Canvas::new(&mut empty, 1, 1, 1).is_none());
    let c = Canvas::new(&mut px, 4, 2, 6).unwrap();
    assert_eq!((c.width(), c.height(), c.pitch()), (4, 2, 6));
    assert!(View::new(&px, 4, 2, 6).is_some());
    assert!(View::new(&px, 5, 2, 6).is_none());
    assert!(View::new(&px, usize::MAX, 1, usize::MAX).is_none());
}

#[test]
fn bitmap_try_new() {
    let mut b = Bitmap::try_new(3, 2, 0x123456).unwrap();
    assert_eq!((b.width(), b.height(), b.pixels().len()), (3, 2, 6));
    assert!(b.pixels().iter().all(|&p| p == 0x123456));
    b.canvas().set_pixel(2, 1, W);
    assert_eq!(b.pixels()[5], W);
    assert_eq!(b.view().pixel(2, 1), Some(W));
    assert!(Bitmap::try_new(0, 5, 0).is_some());
    assert!(Bitmap::try_new(5, 0, 0).is_some());
    // impossible sizes fail without panicking or aborting
    assert!(Bitmap::try_new(usize::MAX, 2, 0).is_none());
    assert!(Bitmap::try_new(1 << 40, 1, 0).is_none());
    assert!(Bitmap::try_new(i32::MAX as usize, i32::MAX as usize, 0).is_none());
    assert!(Bitmap::try_new(1 << 30, 1 << 30, 0).is_none());
}

#[test]
fn blend_formula() {
    assert_eq!(blend(0x102030, 0xAABBCC, 0), 0x102030);
    assert_eq!(blend(0x102030, 0xAABBCC, 255), 0xAABBCC);
    // black + white at 128: (255*128 + 127)/255 = 128; white + black: (255*127 + 127)/255 = 127
    assert_eq!(blend(0x000000, 0xFFFFFF, 128), 0x808080);
    assert_eq!(blend(0xFFFFFF, 0x000000, 128), 0x7F7F7F);
    // channels are independent: red 255 -> 0 and blue 0 -> 255 at alpha 64
    // r: (0*64 + 255*191 + 127)/255 = 191 = 0xBF, b: (255*64 + 127)/255 = 64 = 0x40
    assert_eq!(blend(0xFF0000, 0x0000FF, 64), 0xBF0040);
    // the top byte is dropped
    assert_eq!(blend(0xFF00_0000, 0, 100) >> 24, 0);
    // endpoints are exact for every alpha
    for a in 0..=255u8 {
        assert_eq!(blend(0x00FF00, 0x00FF00, a), 0x00FF00);
    }
}

#[test]
fn fill_rect_exact_and_clipped() {
    let mut b = Buf::new(5, 4, 7);
    b.canvas().fill_rect(r(1, 1, 3, 2), R);
    assert_art(&b, &[".....", ".RRR.", ".RRR.", "....."]);
    assert!(b.padding_intact());
    // each edge
    for (rect, want) in [
        (r(-2, -1, 4, 3), ["RR...", "RR...", ".....", "....."]),
        (r(3, 2, 9, 9), [".....", ".....", "...RR", "...RR"]),
        (r(-9, -9, 99, 99), ["RRRRR", "RRRRR", "RRRRR", "RRRRR"]),
        (r(2, -5, 1, 7), ["..R..", "..R..", ".....", "....."]),
    ] {
        let mut b = Buf::new(5, 4, 7);
        b.canvas().fill_rect(rect, R);
        assert_art(&b, &want);
        assert!(b.padding_intact());
    }
    // the colour keeps 24 bits
    let mut b = Buf::new(1, 1, 1);
    b.canvas().fill_rect(r(0, 0, 1, 1), 0xFF12_3456);
    assert_eq!(b.v[0], 0x12_3456);
}

#[test]
fn fully_outside_or_empty_changes_nothing() {
    let rects = [
        r(5, 0, 3, 3),
        r(-3, 0, 3, 3),
        r(0, 4, 3, 3),
        r(0, -3, 3, 3),
        r(0, 0, 0, 3),
        r(0, 0, 3, 0),
        r(0, 0, -3, 3),
        r(i32::MAX, i32::MAX, i32::MAX, i32::MAX),
        r(i32::MIN, i32::MIN, 5, 5),
        r(i32::MAX - 1, 0, 10, 10),
    ];
    for rect in rects {
        let mut b = Buf::new(5, 4, 6);
        {
            let mut c = b.canvas();
            c.fill_rect(rect, W);
            c.blend_rect(rect, W, 128);
            c.rect_outline(rect, 1, W);
            c.rounded_rect(rect, 3, W);
            c.rounded_rect_outline(rect, 3, 1, W);
        }
        assert!(b.v.iter().enumerate().all(|(i, &p)| p == if i % 6 >= 5 { SENTINEL } else { 0 }), "{rect:?}");
    }
    // a canvas with no pixels
    let mut none: [u32; 0] = [];
    let mut c = Canvas::new(&mut none, 0, 0, 0).unwrap();
    c.fill_rect(r(0, 0, 5, 5), W);
    c.line(0, 0, 9, 9, W);
    c.hline(0, 0, 5, W);
    assert_eq!(c.pixel(0, 0), None);
}

#[test]
fn blend_rect_exact() {
    let mut b = Buf::new(3, 2, 4);
    b.canvas().fill_rect(r(0, 0, 3, 2), 0xFF0000);
    // 0xFF0000 under 0x0000FF at alpha 64: 0xBF0040, in the clipped part only
    b.canvas().blend_rect(r(1, 0, 9, 1), 0x0000FF, 64);
    assert_eq!(b.v[..3], [0xFF0000, 0xBF0040, 0xBF0040]);
    assert_eq!(b.v[4..7], [0xFF0000, 0xFF0000, 0xFF0000]);
    assert!(b.padding_intact());
    // alpha 255 is a fill, alpha 0 changes nothing
    b.canvas().blend_rect(r(0, 1, 3, 1), 0x00FF00, 255);
    assert_eq!(b.v[4..7], [G, G, G]);
    b.canvas().blend_rect(r(0, 1, 3, 1), 0x123456, 0);
    assert_eq!(b.v[4..7], [G, G, G]);
}

#[test]
fn lines_h_v() {
    let mut b = Buf::new(5, 4, 5);
    let mut c = b.canvas();
    c.hline(1, 1, 3, R);
    c.vline(0, -2, 4, G); // y -2..2 -> rows 0,1
    c.hline(3, 3, 10, B);
    c.vline(4, 0, 0, W);
    c.hline(0, 0, -3, W);
    assert_art(&b, &["G....", "GRRR.", ".....", "...BB"]);
}

#[test]
fn line_exact_pixels() {
    // Each expectation is worked out from the rule: along the long axis (n steps), the short axis
    // moves floor((2*k*i + n) / (2*n)) after i steps.
    fn draw(w: usize, h: usize, l: [i32; 4]) -> Buf {
        let mut b = Buf::new(w, h, w + 1);
        b.canvas().line(l[0], l[1], l[2], l[3], W);
        assert!(b.padding_intact());
        b
    }
    // horizontal, vertical, diagonal, single point; both end pixels included
    assert_art(&draw(5, 1, [0, 0, 4, 0]), &["WWWWW"]);
    assert_art(&draw(5, 1, [4, 0, 0, 0]), &["WWWWW"]);
    assert_art(&draw(1, 4, [0, 3, 0, 0]), &["W", "W", "W", "W"]);
    assert_art(&draw(4, 4, [0, 0, 3, 3]), &["W...", ".W..", "..W.", "...W"]);
    assert_art(&draw(4, 4, [3, 0, 0, 3]), &["...W", "..W.", ".W..", "W..."]);
    assert_art(&draw(3, 3, [1, 1, 1, 1]), &["...", ".W.", "..."]);
    // (0,0)-(4,1): n=4, k=1: offsets 0,0,1,1,1 (the exact half at i=2 rounds up)
    let shallow = ["WW...", "..WWW"];
    assert_art(&draw(5, 2, [0, 0, 4, 1]), &shallow);
    // the same line from the other end is the same pixels
    assert_art(&draw(5, 2, [4, 1, 0, 0]), &shallow);
    // steep: (0,0)-(1,4): offsets 0,0,1,1,1 along y
    assert_art(&draw(2, 5, [0, 0, 1, 4]), &["W.", "W.", ".W", ".W", ".W"]);
    assert_art(&draw(2, 5, [1, 4, 0, 0]), &["W.", "W.", ".W", ".W", ".W"]);
    // rising: (0,3)-(4,0): n=4, k=3, offsets floor((6i+4)/8) = 0,1,2,2,3 -> y = 3,2,1,1,0
    assert_art(&draw(5, 4, [0, 3, 4, 0]), &["....W", "..WW.", ".W...", "W...."]);
    // a 2:1 slope, (0,0)-(6,3): n=6, k=3: floor((6i+6)/12) = 0,1,1,2,2,3,3
    assert_art(&draw(7, 4, [0, 0, 6, 3]), &["W......", ".WW....", "...WW..", ".....WW"]);
}

#[test]
fn line_clipping() {
    let draw = |l: [i32; 4]| {
        let mut b = Buf::new(5, 5, 6);
        b.canvas().line(l[0], l[1], l[2], l[3], W);
        assert!(b.padding_intact());
        b
    };
    // starts and ends off the canvas on both sides
    assert_art(&draw([-3, 2, 9, 2]), &[".....", ".....", "WWWWW", ".....", "....."]);
    assert_art(&draw([2, -7, 2, 30]), &["..W..", "..W..", "..W..", "..W..", "..W.."]);
    assert_art(&draw([-10, -10, 10, 10]), &["W....", ".W...", "..W..", "...W.", "....W"]);
    // entering at a corner
    assert_art(&draw([-2, 2, 2, 6]), &[".....", ".....", ".....", ".....", "W...."]);
    // entirely outside: nothing
    for l in [[-5, -5, -1, 9], [5, 0, 9, 9], [0, 5, 4, 9], [-9, 2, -1, 2], [0, -4, 4, -1]] {
        assert!(draw(l).v.iter().enumerate().all(|(i, &p)| p == if i % 6 == 5 { SENTINEL } else { 0 }), "{l:?}");
    }
    // a diagonal that only clips a corner
    assert_art(&draw([3, 4, 9, 10]), &[".....", ".....", ".....", ".....", "...W."]);
    // huge coordinates are fine and fast: the main diagonal through a small canvas
    for l in [
        [-1_000_000_000, -1_000_000_000, 1_000_000_000, 1_000_000_000],
        [i32::MIN, i32::MIN, i32::MAX, i32::MAX],
        [i32::MAX, i32::MAX, i32::MIN, i32::MIN],
    ] {
        assert_art(&draw(l), &["W....", ".W...", "..W..", "...W.", "....W"]);
    }
    // a huge flat line, and a huge steep one
    assert_art(&draw([i32::MIN, 3, i32::MAX, 3]), &[".....", ".....", ".....", "WWWWW", "....."]);
    assert_art(&draw([1, i32::MIN, 1, i32::MAX]), &[".W...", ".W...", ".W...", ".W...", ".W..."]);
    // a shallow huge line: y = x / 1e9 -> still row 0 over this canvas (offset rounds at the half)
    let _ = draw([0, 0, i32::MAX, 1]);
    let _ = draw([i32::MIN, i32::MIN, i32::MAX, i32::MIN + 1]);
}

/// The same line rule, written the obvious way (every step, no clipping maths).
fn reference_line(b: &mut Buf, l: [i32; 4], rgb: u32) {
    let [mut x0, mut y0, mut x1, mut y1] = l.map(|v| v as i64);
    let x_major = (x1 - x0).abs() >= (y1 - y0).abs();
    if (x_major && x1 < x0) || (!x_major && y1 < y0) {
        core::mem::swap(&mut x0, &mut x1);
        core::mem::swap(&mut y0, &mut y1);
    }
    let (n, k) = if x_major { (x1 - x0, (y1 - y0).abs()) } else { (y1 - y0, (x1 - x0).abs()) };
    let mut plot = |x: i64, y: i64| {
        if x >= 0 && y >= 0 && (x as usize) < b.w && (y as usize) < b.h {
            b.v[y as usize * b.pitch + x as usize] = rgb;
        }
    };
    if n == 0 {
        return plot(x0, y0);
    }
    for i in 0..=n {
        let m = (2 * k * i + n) / (2 * n);
        if x_major {
            plot(x0 + i, y0 + if y1 >= y0 { m } else { -m });
        } else {
            plot(x0 + if x1 >= x0 { m } else { -m }, y0 + i);
        }
    }
}

#[test]
fn line_matches_the_unclipped_reference() {
    let mut rng = Lcg(2024);
    for _ in 0..4000 {
        let l = [rng.range(-40, 55), rng.range(-40, 45), rng.range(-40, 55), rng.range(-40, 45)];
        let mut a = Buf::new(16, 12, 18);
        let mut want = Buf::new(16, 12, 18);
        a.canvas().line(l[0], l[1], l[2], l[3], W);
        reference_line(&mut want, l, W);
        assert_eq!(a.v, want.v, "line {l:?}");
    }
}

#[test]
fn outlines() {
    let mut b = Buf::new(6, 5, 6);
    b.canvas().rect_outline(r(0, 0, 6, 5), 1, R);
    assert_art(&b, &["RRRRRR", "R....R", "R....R", "R....R", "RRRRRR"]);
    let mut b = Buf::new(6, 5, 6);
    b.canvas().rect_outline(r(0, 0, 6, 5), 2, G);
    assert_art(&b, &["GGGGGG", "GGGGGG", "GG..GG", "GGGGGG", "GGGGGG"]);
    // too thick: filled
    let mut b = Buf::new(6, 5, 6);
    b.canvas().rect_outline(r(0, 0, 6, 5), 3, B);
    assert_art(&b, &["BBBBBB"; 5]);
    // partly outside: only the part of the frame that is on the canvas
    let mut b = Buf::new(6, 5, 6);
    b.canvas().rect_outline(r(-1, -1, 5, 4), 1, W); // frame x -1..4, y -1..3: right edge col 3, bottom row 2
    assert_art(&b, &["...W..", "...W..", "WWWW..", "......", "......"]);
    // zero and negative thickness do nothing
    let mut b = Buf::new(6, 5, 6);
    b.canvas().rect_outline(r(0, 0, 6, 5), 0, W);
    b.canvas().rect_outline(r(0, 0, 6, 5), -4, W);
    assert!(b.v.iter().all(|&p| p == 0));
}

#[test]
fn rounded_rects() {
    // radius 4 on 8x8: a disc-like corner. Row insets 2, 1, 0, 0 (pixel centres inside the circle)
    let mut b = Buf::new(8, 8, 9);
    b.canvas().rounded_rect(r(0, 0, 8, 8), 4, R);
    assert_art(
        &b,
        &["..RRRR..", ".RRRRRR.", "RRRRRRRR", "RRRRRRRR", "RRRRRRRR", "RRRRRRRR", ".RRRRRR.", "..RRRR.."],
    );
    assert!(b.padding_intact());
    // radius 3: only the corner pixel goes; radius 1 and 0 and negative: a plain rectangle
    let mut b = Buf::new(8, 8, 8);
    b.canvas().rounded_rect(r(0, 0, 8, 8), 3, R);
    assert_art(
        &b,
        &[".RRRRRR.", "RRRRRRRR", "RRRRRRRR", "RRRRRRRR", "RRRRRRRR", "RRRRRRRR", "RRRRRRRR", ".RRRRRR."],
    );
    for radius in [1, 0, -5] {
        let mut b = Buf::new(8, 8, 8);
        b.canvas().rounded_rect(r(0, 0, 8, 8), radius, R);
        assert_art(&b, &["RRRRRRRR"; 8]);
    }
    // a radius that is too big is limited to half the height (2 here)
    let mut b = Buf::new(8, 4, 8);
    b.canvas().rounded_rect(r(0, 0, 8, 4), 100, G);
    assert_art(&b, &[".GGGGGG.", "GGGGGGGG", "GGGGGGGG", ".GGGGGG."]);
    // moved and clipped at the left edge
    let mut b = Buf::new(5, 4, 5);
    b.canvas().rounded_rect(r(-3, 0, 8, 4), 2, B);
    assert_art(&b, &["BBBB.", "BBBBB", "BBBBB", "BBBB."]);
    // the outline: radius 4, thickness 1
    let mut b = Buf::new(8, 8, 9);
    b.canvas().rounded_rect_outline(r(0, 0, 8, 8), 4, 1, W);
    assert_art(
        &b,
        &["..WWWW..", ".W....W.", "W......W", "W......W", "W......W", "W......W", ".W....W.", "..WWWW.."],
    );
    assert!(b.padding_intact());
    // thick outline: filled when it covers everything
    let mut b = Buf::new(8, 4, 8);
    b.canvas().rounded_rect_outline(r(0, 0, 8, 4), 2, 2, W);
    assert_art(&b, &[".WWWWWW.", "WWWWWWWW", "WWWWWWWW", ".WWWWWW."]);
}

#[test]
fn isqrt_is_exact() {
    // exercised through rounded rects of many radii: the corner must stay inside its circle and
    // the next pixel outside it
    for radius in 1..60i32 {
        let size = (radius * 2) as usize;
        let mut b = Buf::new(size, size, size);
        b.canvas().rounded_rect(r(0, 0, size as i32, size as i32), radius, W);
        for y in 0..size {
            for x in 0..size {
                // doubled coordinates of the pixel centre relative to the circle centre
                let (dx, dy) = (2 * x as i64 + 1 - size as i64, 2 * y as i64 + 1 - size as i64);
                let inside = dx * dx + dy * dy <= (size as i64) * (size as i64);
                assert_eq!(b.v[y * size + x] == W, inside, "radius {radius} at ({x}, {y})");
            }
        }
    }
}

fn pic2x3() -> alloc::vec::Vec<u32> {
    source(&[&[R, G, B], &[W, R, G]])
}

#[test]
fn view_accessors() {
    let px = pic2x3();
    let v = View::new(&px, 3, 2, 3).unwrap();
    assert_eq!(v.pixel(1, 1), Some(R));
    assert_eq!(v.pixel(3, 0), None);
    assert_eq!(v.pixel(-1, 0), None);
    assert_eq!(v.pixel(0, 2), None);
    assert_eq!(v.row(1), Some(&px[3..6]));
    assert_eq!(v.row(2), None);
    assert_eq!((v.width(), v.height(), v.pitch()), (3, 2, 3));
}

#[test]
fn blit_exact() {
    let px = pic2x3();
    let v = View::new(&px, 3, 2, 3).unwrap();
    let mut b = Buf::new(5, 4, 6);
    b.canvas().blit(&v, r(0, 0, 3, 2), 1, 1);
    assert_art(&b, &[".....", ".RGB.", ".WRG.", "....."]);
    assert!(b.padding_intact());
    // a part of the source
    let mut b = Buf::new(5, 4, 6);
    b.canvas().blit(&v, r(1, 0, 2, 2), 0, 0);
    assert_art(&b, &["GB...", "RG...", ".....", "....."]);
    // clipped at the left and top of the canvas
    let mut b = Buf::new(5, 4, 6);
    b.canvas().blit(&v, r(0, 0, 3, 2), -1, -1);
    assert_art(&b, &["RG...", ".....", ".....", "....."]);
    // clipped at the right and bottom
    let mut b = Buf::new(5, 4, 6);
    b.canvas().blit(&v, r(0, 0, 3, 2), 4, 3);
    assert_art(&b, &[".....", ".....", ".....", "....R"]);
    // a source rectangle that sticks out of the picture: the missing part is skipped and the rest
    // keeps its place (source cell (0,0) lands at dx + 1, dy + 1)
    let mut b = Buf::new(5, 4, 6);
    b.canvas().blit(&v, r(-1, -1, 6, 6), 0, 0);
    assert_art(&b, &[".....", ".RGB.", ".WRG.", "....."]);
    // nothing to copy
    for (sr, dx, dy) in [(r(0, 0, 0, 2), 0, 0), (r(3, 0, 3, 2), 0, 0), (r(0, 0, 3, 2), 5, 0), (r(0, 0, 3, 2), -3, 0), (r(0, 0, 3, 2), 0, 4), (r(0, 0, 3, 2), i32::MIN, i32::MAX), (r(i32::MAX, 0, 5, 5), 0, 0)] {
        let mut b = Buf::new(5, 4, 6);
        b.canvas().blit(&v, sr, dx, dy);
        assert!(b.v.iter().enumerate().all(|(i, &p)| p == if i % 6 == 5 { SENTINEL } else { 0 }), "{sr:?} {dx} {dy}");
    }
    // the padding of a source with pitch > width is never copied
    let mut padded = alloc::vec![SENTINEL; 4 * 2];
    padded[0] = R;
    padded[1] = G;
    padded[4] = B;
    padded[5] = W;
    let v = View::new(&padded, 2, 2, 4).unwrap();
    let mut b = Buf::new(4, 2, 5);
    b.canvas().blit(&v, r(0, 0, 9, 9), 1, 0);
    assert_art(&b, &[".RG.", ".BW."]);
    assert!(b.padding_intact());
}

#[test]
fn blit_scaled_exact() {
    // up 2x
    let px = source(&[&[R, G], &[B, W]]);
    let v = View::new(&px, 2, 2, 2).unwrap();
    let mut b = Buf::new(4, 4, 6);
    b.canvas().blit_scaled(&v, r(0, 0, 2, 2), r(0, 0, 4, 4));
    assert_art(&b, &["RRGG", "RRGG", "BBWW", "BBWW"]);
    assert!(b.padding_intact());
    // down 2x takes the centre pixels: columns/rows (2i+1)*4/4 = 1 and 3
    let px = source(&[&[R, G, B, W], &[W, B, G, R], &[R, R, R, R], &[G, G, G, G]]);
    let v = View::new(&px, 4, 4, 4).unwrap();
    let mut b = Buf::new(2, 2, 2);
    b.canvas().blit_scaled(&v, r(0, 0, 4, 4), r(0, 0, 2, 2));
    // row 1 = [W,B,G,R] -> cols 1,3 = B,R; row 3 = [G,G,G,G] -> G,G
    assert_art(&b, &["BR", "GG"]);
    // 4 -> 3: sx = (2i+1)*4/6 = 0, 2, 3 ; 3 -> 4: (2i+1)*3/8 = 0, 1, 1, 2
    let px = source(&[&[R, G, B, W]]);
    let v = View::new(&px, 4, 1, 4).unwrap();
    let mut b = Buf::new(3, 1, 3);
    b.canvas().blit_scaled(&v, r(0, 0, 4, 1), r(0, 0, 3, 1));
    assert_art(&b, &["RBW"]);
    let px = source(&[&[R, G, B]]);
    let v = View::new(&px, 3, 1, 3).unwrap();
    let mut b = Buf::new(4, 1, 4);
    b.canvas().blit_scaled(&v, r(0, 0, 3, 1), r(0, 0, 4, 1));
    assert_art(&b, &["RGGB"]);
    // different factors per axis and a sub-rectangle of the source: the cells (1,1) and (2,1)
    // (R, G) twice as wide, and their one row as 3 rows
    let px = source(&[&[R, G, B], &[W, R, G]]);
    let v = View::new(&px, 3, 2, 3).unwrap();
    let mut b = Buf::new(4, 3, 4);
    b.canvas().blit_scaled(&v, r(1, 1, 2, 1), r(0, 0, 4, 3));
    assert_art(&b, &["RRGG", "RRGG", "RRGG"]);
    // the destination clipped at the top left: the pixels that remain keep their source columns
    let px = source(&[&[R, G], &[B, W]]);
    let v = View::new(&px, 2, 2, 2).unwrap();
    let mut b = Buf::new(4, 4, 4);
    b.canvas().blit_scaled(&v, r(0, 0, 2, 2), r(-1, -1, 4, 4));
    assert_art(&b, &["RGG.", "BWW.", "BWW.", "...."]);
    // the destination clipped at the bottom right
    let mut b = Buf::new(4, 4, 4);
    b.canvas().blit_scaled(&v, r(0, 0, 2, 2), r(2, 2, 4, 4));
    assert_art(&b, &["....", "....", "..RR", "..RR"]);
    // the source rectangle sticks out of the picture: those pixels are skipped
    let mut b = Buf::new(8, 2, 8);
    b.canvas().blit_scaled(&v, r(-2, 0, 4, 2), r(0, 0, 8, 2));
    assert_art(&b, &["....RRGG", "....BBWW"]);
    // nothing to do
    let mut b = Buf::new(4, 4, 4);
    b.canvas().blit_scaled(&v, r(0, 0, 0, 2), r(0, 0, 4, 4));
    b.canvas().blit_scaled(&v, r(0, 0, 2, 2), r(0, 0, 4, 0));
    b.canvas().blit_scaled(&v, r(9, 9, 2, 2), r(0, 0, 4, 4));
    b.canvas().blit_scaled(&v, r(0, 0, 2, 2), r(9, 9, 4, 4));
    assert!(b.v.iter().all(|&p| p == 0));
}

#[test]
fn blit_scaled_without_a_column_map_gives_the_same_picture() {
    let mut rng = Lcg(5);
    let px: alloc::vec::Vec<u32> = (0..40 * 30).map(|_| rng.next() & 0xFFFFFF).collect();
    let v = View::new(&px, 40, 30, 40).unwrap();
    for _ in 0..300 {
        let sr = r(rng.range(-10, 45), rng.range(-10, 35), rng.range(-2, 50), rng.range(-2, 40));
        let dr = r(rng.range(-30, 30), rng.range(-30, 30), rng.range(-2, 60), rng.range(-2, 45));
        let mut a = Buf::new(20, 15, 22);
        let mut c = Buf::new(20, 15, 22);
        a.canvas().blit_scaled(&v, sr, dr);
        c.canvas().blit_scaled_without_map(&v, sr, dr);
        assert_eq!(a.v, c.v, "{sr:?} -> {dr:?}");
    }
}

#[test]
fn blit_equals_blit_scaled_at_equal_size() {
    let mut rng = Lcg(77);
    let px: alloc::vec::Vec<u32> = (0..24 * 18).map(|_| rng.next() & 0xFFFFFF).collect();
    let v = View::new(&px, 24, 18, 24).unwrap();
    for _ in 0..400 {
        let (w, h) = (rng.range(-1, 30), rng.range(-1, 22));
        let sr = r(rng.range(-8, 28), rng.range(-8, 20), w, h);
        let (dx, dy) = (rng.range(-30, 30), rng.range(-30, 30));
        let mut a = Buf::new(20, 15, 21);
        let mut c = Buf::new(20, 15, 21);
        a.canvas().blit(&v, sr, dx, dy);
        c.canvas().blit_scaled_without_map(&v, sr, r(dx, dy, w, h));
        let mut d = Buf::new(20, 15, 21);
        d.canvas().blit_scaled(&v, sr, r(dx, dy, w, h));
        assert_eq!(a.v, d.v, "{sr:?} -> {dx},{dy}");
        // the per-pixel path agrees with the row-copy path too
        assert_eq!(a.v, c.v, "{sr:?} -> {dx},{dy} (no map)");
    }
}

#[test]
fn random_ops_never_panic_nor_touch_padding() {
    let mut rng = Lcg(0xC0FFEE);
    let src_px: alloc::vec::Vec<u32> = (0..9 * 7).map(|_| rng.next()).collect();
    let src = View::new(&src_px, 9, 7, 9).unwrap();
    let mut b = Buf::new(17, 11, 23);
    for step in 0..6000 {
        let rect = r(rng.wild(40), rng.wild(40), rng.wild(40), rng.wild(40));
        let rect2 = r(rng.wild(40), rng.wild(40), rng.wild(40), rng.wild(40));
        let color = rng.next();
        let mut c = b.canvas();
        match step % 12 {
            0 => c.fill_rect(rect, color),
            1 => c.blend_rect(rect, color, rng.next() as u8),
            2 => c.hline(rect.x, rect.y, rect.w, color),
            3 => c.vline(rect.x, rect.y, rect.h, color),
            4 => c.line(rect.x, rect.y, rect2.x, rect2.y, color),
            5 => c.rect_outline(rect, rng.wild(6), color),
            6 => c.rounded_rect(rect, rng.wild(20), color),
            7 => c.rounded_rect_outline(rect, rng.wild(20), rng.wild(6), color),
            8 => c.blit(&src, rect, rect2.x, rect2.y),
            9 => c.blit_scaled(&src, rect, rect2),
            10 => c.set_pixel(rect.x, rect.y, color),
            _ => c.blit_scaled_without_map(&src, rect, rect2),
        }
        if step % 500 == 0 {
            assert!(b.padding_intact(), "padding touched at step {step}");
        }
    }
    assert!(b.padding_intact());
    // the picture itself stays 24-bit for everything but blits (which copy verbatim)
    let mut b = Buf::new(8, 8, 8);
    let mut c = b.canvas();
    c.fill_rect(r(0, 0, 8, 8), 0xFFFF_FFFF);
    c.blend_rect(r(0, 0, 4, 8), 0xFFFF_FFFF, 100);
    c.line(0, 0, 7, 7, 0xAB12_3456);
    c.rounded_rect(r(2, 2, 4, 4), 2, 0x7700_0000);
    assert!(b.v.iter().all(|&p| p >> 24 == 0));
}

#[test]
fn drawing_into_the_last_row_without_padding() {
    // pitch > width but the slice ends right after the last row's pixels
    let mut px = alloc::vec![0u32; 2 * 6 + 3];
    let mut c = Canvas::new(&mut px, 3, 3, 6).unwrap();
    c.fill_rect(r(0, 0, 9, 9), W);
    c.line(0, 2, 2, 2, R);
    c.blit(&View::new(&[G; 9], 3, 3, 3).unwrap(), r(0, 0, 3, 3), 0, 0);
    assert_eq!(px.iter().filter(|&&p| p == G).count(), 9);
    // the padding of the first two rows was never written
    assert!([3, 4, 5, 9, 10, 11].iter().all(|&i| px[i] == 0));
}
