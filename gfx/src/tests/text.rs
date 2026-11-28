use super::{assert_art, Buf, Lcg, B, G, R, W};
use crate::text::{glyph, text, text_bold};
use crate::{text_width, Font};

/// A 4x6 test font: 256 glyphs of 6 rows, 1 byte per row, the top 4 bits used (bit 7 leftmost).
/// Glyph `A` (65) is a letter-like shape, `B` (66) is a solid block, `.` (46) a dot, all other
/// glyphs are blank.
///
/// ```text
/// A:  .XX.   B: XXXX   .: ....
///     X..X      XXXX      ....
///     XXXX      XXXX      ....
///     X..X      XXXX      ....
///     X..X      XXXX      ..X.   (row 4 only: a single dot at column 2)
///     ....      XXXX      ....
/// ```
pub(super) fn font4x6() -> alloc::vec::Vec<u8> {
    let mut d = alloc::vec![0u8; 256 * 6];
    let a: [u8; 6] = [0b0110_0000, 0b1001_0000, 0b1111_0000, 0b1001_0000, 0b1001_0000, 0];
    d[65 * 6..65 * 6 + 6].copy_from_slice(&a);
    d[66 * 6..66 * 6 + 6].copy_from_slice(&[0xF0; 6]);
    d[46 * 6 + 4] = 0b0010_0000;
    d
}

#[test]
fn font_new_checks() {
    let d = font4x6();
    assert!(Font::new(4, 6, &d).is_some());
    assert!(Font::new(0, 6, &d).is_none());
    assert!(Font::new(17, 6, &alloc::vec![0u8; 256 * 6 * 3]).is_none());
    assert!(Font::new(16, 6, &alloc::vec![0u8; 256 * 6 * 2]).is_some());
    assert!(Font::new(4, 0, &d).is_none());
    assert!(Font::new(4, 33, &alloc::vec![0u8; 256 * 33]).is_none());
    assert!(Font::new(4, 32, &alloc::vec![0u8; 256 * 32]).is_some());
    // too short by one byte
    assert!(Font::new(4, 6, &d[..d.len() - 1]).is_none());
    // a wide font needs two bytes per row
    assert!(Font::new(9, 6, &d).is_none());
    assert!(Font::new(9, 6, &alloc::vec![0u8; 256 * 6 * 2]).is_some());
    // a longer slice is fine
    let mut long = d.clone();
    long.push(0);
    assert!(Font::new(4, 6, &long).is_some());
    // the BIOS font shape
    assert!(Font::new(8, 16, &alloc::vec![0u8; 4096]).is_some());
    assert!(Font::new(8, 16, &alloc::vec![0u8; 4095]).is_none());
    let f = Font::new(4, 6, &d).unwrap();
    assert_eq!((f.width(), f.height(), f.bytes_per_row()), (4, 6, 1));
    assert_eq!(f.glyph_data(66).unwrap(), &[0xF0; 6]);
}

#[test]
fn glyph_scale_1() {
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    let mut b = Buf::new(6, 7, 8);
    glyph(&mut b.canvas(), &f, b'A', 1, 0, 4, 6, W, None);
    assert_art(&b, &["..WW..", ".W..W.", ".WWWW.", ".W..W.", ".W..W.", "......", "......"]);
    assert!(b.padding_intact());
}

#[test]
fn glyph_opaque_background() {
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    let mut b = Buf::new(5, 6, 5);
    glyph(&mut b.canvas(), &f, b'A', 0, 0, 4, 6, R, Some(B));
    // the column right of the cell is not touched
    assert_art(&b, &["BRRB.", "RBBR.", "RRRR.", "RBBR.", "RBBR.", "BBBB."]);
    // transparent keeps what was there
    let mut c = Buf::new(5, 6, 5);
    c.canvas().fill_rect(crate::Rect::new(0, 0, 5, 6), G);
    glyph(&mut c.canvas(), &f, b'A', 0, 0, 4, 6, R, None);
    assert_art(&c, &["GRRGG", "RGGRG", "RRRRG", "RGGRG", "RGGRG", "GGGGG"]);
}

#[test]
fn glyph_scale_2() {
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    // the dot: one set pixel at font (2, 4); at 2x it is a 2x2 block at (4..6, 8..10)
    let mut b = Buf::new(8, 12, 8);
    glyph(&mut b.canvas(), &f, b'.', 0, 0, 8, 12, W, None);
    assert_art(
        &b,
        &["........", "........", "........", "........", "........", "........", "........", "........", "....WW..", "....WW..", "........", "........"],
    );
    // A at 2x: every font pixel becomes 2x2
    let mut b = Buf::new(8, 12, 8);
    glyph(&mut b.canvas(), &f, b'A', 0, 0, 8, 12, G, None);
    assert_art(
        &b,
        &[
            "..GGGG..", "..GGGG..", "GG....GG", "GG....GG", "GGGGGGGG", "GGGGGGGG", "GG....GG", "GG....GG", "GG....GG",
            "GG....GG", "........", "........",
        ],
    );
}

#[test]
fn glyph_non_integer_cell() {
    // cell 6 wide, 9 tall from a 4x6 font: column c takes font column c*4/6 -> 0,0,1,2,2,3;
    // row r takes font row r*6/9 -> 0,0,1,2,2,3,4,4,5.
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    let mut b = Buf::new(6, 9, 6);
    glyph(&mut b.canvas(), &f, b'A', 0, 0, 6, 9, W, None);
    assert_art(
        &b,
        &[
            // font row 0 ".XX." -> cols 0,0,1,2,2,3 = . . X X X .
            "..WWW.", "..WWW.",
            // font row 1 "X..X" -> X X . . . X
            "WW...W",
            // font row 2 "XXXX"
            "WWWWWW", "WWWWWW",
            // font row 3 "X..X"
            "WW...W",
            // font row 4 "X..X" (twice)
            "WW...W", "WW...W",
            // font row 5 blank
            "......",
        ],
    );
    // a smaller cell drops rows and columns: 3 wide (cols 0,1,2 -> font 0,1,2), 4 tall
    // (rows 0..3 -> font rows 0,1,3,4)
    let mut b = Buf::new(3, 4, 3);
    glyph(&mut b.canvas(), &f, b'A', 0, 0, 3, 4, W, None);
    assert_art(&b, &[".WW", "W..", "W..", "W.."]);
}

#[test]
fn glyph_clipping() {
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    // the solid block B, partly off every edge
    let mut b = Buf::new(5, 5, 7);
    let mut c = b.canvas();
    glyph(&mut c, &f, b'B', -2, -3, 4, 6, R, None); // keeps cols 0..2, rows 0..3
    glyph(&mut c, &f, b'B', 4, 3, 4, 6, G, None); // keeps col 4, rows 3..5
    assert_art(&b, &["RR...", "RR...", "RR...", "....G", "....G"]);
    assert!(b.padding_intact());
    // fully outside, in every direction, and degenerate cells: nothing changes
    let mut b = Buf::new(4, 4, 4);
    let mut c = b.canvas();
    for (x, y) in [(-4, 0), (4, 0), (0, -6), (0, 4), (i32::MIN, 0), (i32::MAX, i32::MAX), (0, i32::MIN)] {
        glyph(&mut c, &f, b'B', x, y, 4, 6, W, Some(R));
    }
    glyph(&mut c, &f, b'B', 0, 0, 0, 6, W, Some(R));
    glyph(&mut c, &f, b'B', 0, 0, 4, 0, W, Some(R));
    glyph(&mut c, &f, b'B', 0, 0, -4, 6, W, Some(R));
    assert!(b.v.iter().all(|&p| p == 0));
    // a huge cell is clipped, not looped over: 2^30 wide cell, only the visible part is drawn
    let mut b = Buf::new(4, 2, 4);
    glyph(&mut b.canvas(), &f, b'B', -1_000_000_000, 0, 1 << 30, 6, W, None);
    assert_art(&b, &["WWWW", "WWWW"]);
}

#[test]
fn text_rows() {
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    let mut b = Buf::new(10, 6, 10);
    text(&mut b.canvas(), &f, 0, 0, b"A.B", 4, 6, W, Some(R));
    // cell 0 = A on red, cell 1 = the dot on red (cols 4..8), cell 2 = B (clipped at col 10)
    assert_art(&b, &["RWWRRRRRWW", "WRRWRRRRWW", "WWWWRRRRWW", "WRRWRRRRWW", "WRRWRRWRWW", "RRRRRRRRWW"]);
    // a cell 5 wide from a 4-wide font: font column 0 is doubled (cell columns 0,1), the others
    // are single (2, 3, 4); B starts at x = 5
    let mut b = Buf::new(12, 6, 12);
    text(&mut b.canvas(), &f, 0, 0, b"AB", 5, 6, G, None);
    assert_art(
        &b,
        &["..GG.GGGGG..", "GG..GGGGGG..", "GGGGGGGGGG..", "GG..GGGGGG..", "GG..GGGGGG..", ".....GGGGG.."],
    );
    // text starting off the left edge and running off the right: the middle shows
    let mut b = Buf::new(6, 6, 6);
    text(&mut b.canvas(), &f, -6, 0, b"BBBB", 4, 6, W, None);
    // cells at x = -6..-2, -2..2, 2..6, 6..10: columns 0,1 from cell 1, columns 2..6 cell 2
    assert!(b.v.iter().all(|&p| p == W));
    assert_eq!(text_width(3, 8), 24);
    assert_eq!(text_width(0, 8), 0);
    assert_eq!(text_width(5, 0), 0);
    assert_eq!(text_width(5, -3), 0);
    assert_eq!(text_width(usize::MAX, i32::MAX), i64::MAX);
    assert_eq!(text_width(1 << 40, 1 << 30), i64::MAX);
}

#[test]
fn text_bold_double_strikes() {
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    let mut b = Buf::new(7, 6, 7);
    text_bold(&mut b.canvas(), &f, 0, 0, b"A", 4, 6, W, None);
    // each stroke is one pixel wider, to the right
    assert_art(&b, &[".WWW...", "WW.WW..", "WWWWW..", "WW.WW..", "WW.WW..", "......."]);
}

#[test]
fn text_matches_the_kernel_mapping() {
    // display.rs: col_map[x] = x * 8 / cell_w and row_map[y] = y * 16 / cell_h (capped at 7 and
    // 15), then `bits[row_map[y]] & (0x80 >> col_map[x])`. A made-up 8x16 font, to compare every
    // pixel for several cell sizes (scales 100%..300%, and uneven ones).
    let mut rng = Lcg(7);
    let data: alloc::vec::Vec<u8> = (0..4096).map(|_| rng.next() as u8).collect();
    let f = Font::new(8, 16, &data).unwrap();
    for &(cw, ch) in &[(8usize, 16usize), (16, 32), (24, 48), (10, 20), (13, 27), (7, 11), (9, 40), (5, 9), (1, 1), (40, 17)] {
        for &c in &[0u8, 1, b'A', 0x80, 0xFF] {
            let mut b = Buf::new(cw, ch, cw);
            glyph(&mut b.canvas(), &f, c, 0, 0, cw as i32, ch as i32, W, Some(0));
            let glyph_bytes = &data[c as usize * 16..][..16];
            for y in 0..ch {
                for x in 0..cw {
                    let (col, row) = ((x * 8 / cw).min(7), (y * 16 / ch).min(15));
                    let on = glyph_bytes[row] & (0x80 >> col) != 0;
                    let want = if on { W } else { 0 };
                    assert_eq!(b.v[y * cw + x], want, "cell {cw}x{ch} char {c} at ({x}, {y})");
                }
            }
        }
    }
}

#[test]
fn text_random_never_panics() {
    let mut rng = Lcg(31337);
    let d = font4x6();
    let f = Font::new(4, 6, &d).unwrap();
    let mut b = Buf::new(13, 9, 16);
    let mut bytes = [0u8; 12];
    for _ in 0..1500 {
        for v in bytes.iter_mut() {
            *v = [b'A', b'B', b'.', 0][rng.next() as usize % 4];
        }
        let n = rng.range(0, 12) as usize;
        let bg = if rng.next().is_multiple_of(2) { Some(rng.next()) } else { None };
        let (x, y, cw, chh) = (rng.wild(30), rng.wild(30), rng.wild(12), rng.wild(12));
        let mut c = b.canvas();
        if rng.next().is_multiple_of(2) {
            text(&mut c, &f, x, y, &bytes[..n], cw, chh, rng.next(), bg);
        } else {
            text_bold(&mut c, &f, x, y, &bytes[..n], cw, chh, rng.next(), bg);
        }
        glyph(&mut c, &f, bytes[0], x, y, cw, chh, rng.next(), bg);
    }
    assert!(b.padding_intact());
}
