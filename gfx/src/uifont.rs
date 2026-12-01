//! The desktop's UI font: pre-rasterised 1-bit strikes of a proportional font, read in place from
//! a byte blob (no copy, no allocation).
//!
//! The blob is made by `gfx/tools/make_ui_font.py` from the TrueType files in
//! `third_party/fonts/open-sans/` and committed as `third_party/fonts/open-sans/ui-font.dat`
//! ([`UI_FONT_DATA`]). That file is font software under the SIL Open Font License 1.1, not under
//! the VexOS license; it carries its own notice ([`UiFont::notice`]).
//!
//! The format (little-endian):
//!
//! | at | what |
//! |---|---|
//! | 0 | `"VXUF"`, u16 version (1), u16 `n` |
//! | 8 | the notice: `n` bytes of ASCII |
//! | then | zero bytes up to a multiple of 4; u16 strike count, u16 zero |
//! | then | 24 bytes per strike: u16 px, u8 flags (bit 0 bold), u8 first character, u8 count, u8 ascent, u8 descent, u8 cap height, u8 x-height, 3 zero bytes, u32 glyph table offset, u32 bitmap offset, u32 bitmap length |
//! | glyph table | 12 bytes per character: u8 advance, i8 left, i8 top (rows above the baseline), u8 width, u8 height, 3 zero bytes, u32 offset of its bits in the strike's bitmap |
//! | bitmap | each glyph's rows one after another, 1 bit per pixel, most significant bit first, starting on a byte |
//!
//! [`UiFont::parse`] checks every offset and length, so a damaged blob is refused (`None`) and the
//! caller falls back to the 8x16 font; drawing never reads outside the blob.

use crate::canvas::Canvas;

/// The UI font that ships with VexOS (regular and bold, printable ASCII, at 12, 18, 24, 30, 36,
/// 48 and 96 px).
pub static UI_FONT_DATA: &[u8] = include_bytes!("../../third_party/fonts/open-sans/ui-font.dat");

const MAGIC: &[u8; 4] = b"VXUF";
const STRIKE_ENTRY: usize = 24;
const GLYPH_ENTRY: usize = 12;
/// More strikes than any sensible file has: a bound for the lookups.
const MAX_STRIKES: usize = 64;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// A parsed UI font blob.
#[derive(Clone, Copy, Debug)]
pub struct UiFont<'a> {
    data: &'a [u8],
    notice: &'a str,
    /// Where the strike entries start, and how many there are (all checked by `parse`).
    table: usize,
    count: usize,
}

impl<'a> UiFont<'a> {
    /// Reads a blob; `None` if anything in it is out of range or malformed.
    pub fn parse(data: &'a [u8]) -> Option<UiFont<'a>> {
        if data.get(0..4)? != MAGIC || u16_at(data, 4)? != 1 {
            return None;
        }
        let n = u16_at(data, 6)? as usize;
        let notice = core::str::from_utf8(data.get(8..8 + n)?).ok()?;
        if !notice.is_ascii() {
            return None;
        }
        let at = (8 + n).div_ceil(4) * 4;
        let count = u16_at(data, at)? as usize;
        if count == 0 || count > MAX_STRIKES {
            return None;
        }
        let font = UiFont { data, notice, table: at + 4, count };
        for i in 0..count {
            font.strike_at(i)?;
        }
        Some(font)
    }

    /// The font's copyright and license notice, as stored in the blob.
    pub fn notice(&self) -> &'a str {
        self.notice
    }

    /// The number of strikes.
    pub fn strike_count(&self) -> usize {
        self.count
    }

    /// Strike `i` (in file order), or `None` past the end.
    pub fn strike_at(&self, i: usize) -> Option<Strike<'a>> {
        if i >= self.count {
            return None;
        }
        let d = self.data;
        let e = self.table + i * STRIKE_ENTRY;
        let entry = d.get(e..e + STRIKE_ENTRY)?;
        let px = u16_at(entry, 0)? as i32;
        let (flags, first, count) = (entry[2], entry[3], entry[4] as usize);
        let (ascent, descent, cap, x_height) = (entry[5] as i32, entry[6] as i32, entry[7] as i32, entry[8] as i32);
        let glyphs_at = u32_at(entry, 12)? as usize;
        let bits_at = u32_at(entry, 16)? as usize;
        let bits_len = u32_at(entry, 20)? as usize;
        if px <= 0 || count == 0 || first as usize + count > 256 {
            return None;
        }
        let glyphs = d.get(glyphs_at..glyphs_at.checked_add(count * GLYPH_ENTRY)?)?;
        let bits = d.get(bits_at..bits_at.checked_add(bits_len)?)?;
        // Every glyph's bits must lie inside the bitmap.
        for g in glyphs.chunks_exact(GLYPH_ENTRY) {
            let (w, h) = (g[3] as usize, g[4] as usize);
            let off = u32_at(g, 8)? as usize;
            if off.checked_add((w * h).div_ceil(8))? > bits.len() {
                return None;
            }
        }
        Some(Strike { px, bold: flags & 1 != 0, first, count, ascent, descent, cap, x_height, glyphs, bits })
    }

    /// The strike of exactly `px` pixels in the given weight.
    pub fn strike(&self, px: i32, bold: bool) -> Option<Strike<'a>> {
        (0..self.count).filter_map(|i| self.strike_at(i)).find(|s| s.px == px && s.bold == bold)
    }

    /// The strike for a wanted size: exactly `px` if there is one, else the largest one smaller
    /// than `px`, else the smallest one (all in the given weight).
    pub fn strike_for(&self, px: i32, bold: bool) -> Option<Strike<'a>> {
        let mut below: Option<Strike<'a>> = None;
        let mut smallest: Option<Strike<'a>> = None;
        for s in (0..self.count).filter_map(|i| self.strike_at(i)).filter(|s| s.bold == bold) {
            if s.px <= px && below.is_none_or(|b| s.px > b.px) {
                below = Some(s);
            }
            if smallest.is_none_or(|m| s.px < m.px) {
                smallest = Some(s);
            }
        }
        below.or(smallest)
    }
}

/// One size and weight of the UI font.
#[derive(Clone, Copy, Debug)]
pub struct Strike<'a> {
    px: i32,
    bold: bool,
    first: u8,
    count: usize,
    ascent: i32,
    descent: i32,
    cap: i32,
    x_height: i32,
    glyphs: &'a [u8],
    bits: &'a [u8],
}

/// One character of a strike: its advance, and its bitmap placed relative to the pen position on
/// the baseline (`left` pixels right of it, its top row `top` rows above the baseline).
#[derive(Clone, Copy, Debug)]
pub struct Glyph<'a> {
    pub advance: i32,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    bits: &'a [u8],
}

impl Glyph<'_> {
    /// Whether the pixel at column `x`, row `y` of the bitmap is set.
    pub fn pixel(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return false;
        }
        let i = (y * self.width + x) as usize;
        self.bits.get(i / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0)
    }
}

impl<'a> Strike<'a> {
    /// The nominal size in pixels (12 for the 100% size).
    pub fn px(&self) -> i32 {
        self.px
    }

    pub fn bold(&self) -> bool {
        self.bold
    }

    /// Pixels above the baseline that the font's tallest parts may reach.
    pub fn ascent(&self) -> i32 {
        self.ascent
    }

    /// Pixels below the baseline.
    pub fn descent(&self) -> i32 {
        self.descent
    }

    /// The height of a capital `H`.
    pub fn cap_height(&self) -> i32 {
        self.cap
    }

    /// The height of `x`.
    pub fn x_height(&self) -> i32 {
        self.x_height
    }

    /// The glyph of byte `ch`, or `None` if the strike has none (the caller draws a fallback).
    pub fn glyph(&self, ch: u8) -> Option<Glyph<'a>> {
        let i = (ch as usize).checked_sub(self.first as usize)?;
        if i >= self.count {
            return None;
        }
        let g = self.glyphs.get(i * GLYPH_ENTRY..(i + 1) * GLYPH_ENTRY)?;
        let (width, height) = (g[3] as i32, g[4] as i32);
        let off = u32_at(g, 8)? as usize;
        let bits = self.bits.get(off..off + ((width * height) as usize).div_ceil(8))?;
        Some(Glyph { advance: g[0] as i32, left: g[1] as i8 as i32, top: g[2] as i8 as i32, width, height, bits })
    }

    /// The width of `text` in pixels, or `None` if a character is missing.
    pub fn width(&self, text: &[u8]) -> Option<i64> {
        text.iter().try_fold(0i64, |w, &c| Some(w + self.glyph(c)?.advance as i64))
    }

    /// Draws one glyph with its pen position at `x` on the baseline `baseline`; returns its
    /// advance (0 if the strike has no such glyph, and nothing is drawn).
    pub fn draw_glyph(&self, canvas: &mut Canvas, ch: u8, x: i64, baseline: i64, fg: u32) -> i32 {
        let Some(g) = self.glyph(ch) else { return 0 };
        draw_bits(canvas, &g, x + g.left as i64, baseline - g.top as i64, fg & 0x00FF_FFFF);
        g.advance
    }
}

/// Sets the glyph's pixels with their top-left at `x`, `y`, in runs.
fn draw_bits(canvas: &mut Canvas, g: &Glyph, x: i64, y: i64, fg: u32) {
    let (cw, chh) = (canvas.width() as i64, canvas.height() as i64);
    if x >= cw || y >= chh || x + g.width as i64 <= 0 || y + g.height as i64 <= 0 {
        return;
    }
    for r in 0..g.height {
        let py = y + r as i64;
        if py < 0 || py >= chh {
            continue;
        }
        let mut c = 0;
        while c < g.width {
            if !g.pixel(c, r) {
                c += 1;
                continue;
            }
            let start = c;
            while c < g.width && g.pixel(c, r) {
                c += 1;
            }
            canvas.span(py, x + start as i64, x + c as i64, fg);
        }
    }
}
