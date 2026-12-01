//! Host tests. Shared helpers here; `rect`, `canvas`, `text`, `fixed`, `g3d` and `obj` hold the tests,
//! `golden` and `g3d_golden` whole scenes.

mod canvas;
mod fixed;
mod g3d;
mod g3d_golden;
mod golden;
mod obj;
mod rect;
mod text;
mod ui;
mod ui_golden;
mod uifont;

use crate::Canvas;

/// A small deterministic generator (an LCG), so the random tests need no crate and always run the
/// same sequence.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }

    /// A number in `lo..=hi`.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        let span = (hi as i64 - lo as i64 + 1) as u64;
        (lo as i64 + (self.next() as u64 % span) as i64) as i32
    }

    /// Mostly small numbers, sometimes huge ones near the `i32` limits.
    pub fn wild(&mut self, small: i32) -> i32 {
        match self.next() % 16 {
            0 => i32::MAX - self.range(0, 3),
            1 => i32::MIN + self.range(0, 3),
            2 => self.range(i32::MIN, i32::MAX),
            _ => self.range(-small, small),
        }
    }
}

/// CRC-32 (the usual IEEE polynomial) of the pixels as little-endian bytes.
pub fn crc32(pixels: &[u32]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for p in pixels {
        for byte in p.to_le_bytes() {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
    }
    !crc
}

#[test]
fn crc32_known_value() {
    // The CRC-32 of the ASCII bytes "1234" (as one little-endian word) is the well-known one.
    assert_eq!(crc32(&[0x3433_3231]), 0x9BE3_E0A3);
}

/// The value written into the padding of a [`Buf`].
pub const SENTINEL: u32 = 0xDEAD_BEEF;

/// A pixel buffer with `pitch >= width` whose padding holds sentinels.
pub struct Buf {
    pub v: alloc::vec::Vec<u32>,
    pub w: usize,
    pub h: usize,
    pub pitch: usize,
}

impl Buf {
    /// All pixels `0`, padding `SENTINEL`.
    pub fn new(w: usize, h: usize, pitch: usize) -> Buf {
        let mut v = alloc::vec![0u32; (pitch * h).max(1)];
        for y in 0..h {
            for x in w..pitch {
                v[y * pitch + x] = SENTINEL;
            }
        }
        Buf { v, w, h, pitch }
    }

    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas::new(&mut self.v, self.w, self.h, self.pitch).unwrap()
    }

    pub fn padding_intact(&self) -> bool {
        (0..self.h).all(|y| (self.w..self.pitch).all(|x| self.v[y * self.pitch + x] == SENTINEL))
    }

    /// The picture as one string per row: `.` for 0, a letter for the known colours (see
    /// [`glyph_of`]), `?` for anything else.
    pub fn art(&self) -> alloc::vec::Vec<alloc::string::String> {
        (0..self.h)
            .map(|y| (0..self.w).map(|x| glyph_of(self.v[y * self.pitch + x])).collect())
            .collect()
    }
}

pub const R: u32 = 0xFF0000;
pub const G: u32 = 0x00FF00;
pub const B: u32 = 0x0000FF;
pub const W: u32 = 0xFFFFFF;

pub fn glyph_of(p: u32) -> char {
    match p {
        0 => '.',
        R => 'R',
        G => 'G',
        B => 'B',
        W => 'W',
        _ => '?',
    }
}

/// Asserts that the picture equals the given rows.
#[track_caller]
pub fn assert_art(buf: &Buf, rows: &[&str]) {
    let got = buf.art();
    let want: alloc::vec::Vec<alloc::string::String> = rows.iter().map(|r| (*r).into()).collect();
    assert_eq!(got, want, "\ngot:\n{}\nwant:\n{}", got.join("\n"), want.join("\n"));
}
