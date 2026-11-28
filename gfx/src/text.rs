//! Glyphs and text from a bitmap font that the caller passes in.
//!
//! The pixel mapping is the one `kernel/src/display.rs` uses for its text cells (`Fb::new`'s
//! `col_map`/`row_map`, applied in `draw_cell`): a cell of `cell_w` x `cell_h` pixels shows the
//! font pixel `(c * font.width / cell_w, r * font.height / cell_h)` at column `c`, row `r`
//! (integer division). Columns and rows are repeated when the cell is bigger than the glyph and
//! dropped when it is smaller. The kernel's `.min(FONT_WIDTH - 1)` never takes effect, because
//! `c < cell_w` already gives a font column below `font.width`.

use crate::canvas::Canvas;

/// A bitmap font of 256 glyphs, one bit per pixel.
///
/// Glyph `c` starts at `data[c * height * bytes_per_row]` with `bytes_per_row = (width + 7) / 8`;
/// each glyph row is `bytes_per_row` bytes, and the most significant bit of the first byte is the
/// leftmost pixel. The video BIOS's font is width 8, height 16 (4096 bytes).
#[derive(Clone, Copy, Debug)]
pub struct Font<'a> {
    width: u32,
    height: u32,
    data: &'a [u8],
}

impl<'a> Font<'a> {
    /// `None` unless `width` is 1..=16, `height` is 1..=32 and `data` holds all 256 glyphs (a
    /// longer slice is fine, the rest is ignored).
    pub fn new(width: u32, height: u32, data: &'a [u8]) -> Option<Font<'a>> {
        if !(1..=16).contains(&width) || !(1..=32).contains(&height) {
            return None;
        }
        let needed = 256 * height as usize * (width as usize).div_ceil(8);
        if data.len() < needed {
            return None;
        }
        Some(Font { width, height, data })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bytes_per_row(&self) -> usize {
        (self.width as usize).div_ceil(8)
    }

    /// The bytes of glyph `ch`: `height` rows of `bytes_per_row` bytes.
    pub fn glyph_data(&self, ch: u8) -> Option<&'a [u8]> {
        let size = self.height as usize * self.bytes_per_row();
        self.data.get(ch as usize * size..(ch as usize + 1) * size)
    }
}

/// The width of `len` cells of `cell_w` pixels, saturating (0 if `cell_w <= 0`).
pub fn text_width(len: usize, cell_w: i32) -> i64 {
    if cell_w <= 0 {
        return 0;
    }
    (len.min(i64::MAX as usize) as i64).saturating_mul(cell_w as i64)
}

/// Draws one glyph stretched to a `cell_w` x `cell_h` cell whose top-left corner is `x`, `y`:
/// set pixels in `fg`, the others in `bg` (`None` leaves them alone). The mapping is described in
/// the module docs. Everything is clipped to the canvas; an empty cell draws nothing.
#[allow(clippy::too_many_arguments)]
pub fn glyph(
    canvas: &mut Canvas,
    font: &Font,
    ch: u8,
    x: i32,
    y: i32,
    cell_w: i32,
    cell_h: i32,
    fg: u32,
    bg: Option<u32>,
) {
    glyph_at(canvas, font, ch, x as i64, y as i64, cell_w, cell_h, fg & 0x00FF_FFFF, bg.map(|b| b & 0x00FF_FFFF));
}

#[allow(clippy::too_many_arguments)]
fn glyph_at(
    canvas: &mut Canvas,
    font: &Font,
    ch: u8,
    x: i64,
    y: i64,
    cell_w: i32,
    cell_h: i32,
    fg: u32,
    bg: Option<u32>,
) {
    if cell_w <= 0 || cell_h <= 0 {
        return;
    }
    let (cw, ch_px) = (cell_w as i64, cell_h as i64);
    let Some(rows) = font.glyph_data(ch) else { return };
    // The cell rows and columns that are on the canvas.
    let (r0, r1) = ((-y).max(0), (canvas.height() as i64 - y).min(ch_px));
    if r0 >= r1 || x >= canvas.width() as i64 || x + cw <= 0 {
        return;
    }
    let (fw, fh) = (font.width as i64, font.height as i64);
    let bpr = font.bytes_per_row();
    for r in r0..r1 {
        let font_row = (r * fh / ch_px) as usize;
        let Some(bits) = rows.get(font_row * bpr..(font_row + 1) * bpr) else { continue };
        // Font column k covers the cell columns c with c * fw / cw == k, which are
        // ceil(k * cw / fw) .. ceil((k + 1) * cw / fw). No per-pixel division.
        for k in 0..fw {
            let on = bits[k as usize / 8] & (0x80 >> (k % 8)) != 0;
            let Some(color) = (if on { Some(fg) } else { bg }) else { continue };
            let c0 = (k * cw + fw - 1) / fw;
            let c1 = ((k + 1) * cw + fw - 1) / fw;
            canvas.span(y + r, x + c0, x + c1, color);
        }
    }
}

/// Draws a row of glyphs, one per byte, in cells of `cell_w` x `cell_h` starting at `x`, `y`
/// (see [`glyph`]). `bg` fills the cells' unset pixels (`None` is transparent).
#[allow(clippy::too_many_arguments)]
pub fn text(
    canvas: &mut Canvas,
    font: &Font,
    x: i32,
    y: i32,
    bytes: &[u8],
    cell_w: i32,
    cell_h: i32,
    fg: u32,
    bg: Option<u32>,
) {
    text_at(canvas, font, x as i64, y as i64, bytes, cell_w, cell_h, fg & 0x00FF_FFFF, bg.map(|b| b & 0x00FF_FFFF));
}

#[allow(clippy::too_many_arguments)]
fn text_at(
    canvas: &mut Canvas,
    font: &Font,
    x: i64,
    y: i64,
    bytes: &[u8],
    cell_w: i32,
    cell_h: i32,
    fg: u32,
    bg: Option<u32>,
) {
    if cell_w <= 0 || cell_h <= 0 {
        return;
    }
    let mut cx = x;
    for &b in bytes {
        if cx >= canvas.width() as i64 {
            break;
        }
        glyph_at(canvas, font, b, cx, y, cell_w, cell_h, fg, bg);
        cx += cell_w as i64;
    }
}

/// Like [`text`], in fake bold: the text is drawn, then its set pixels once more one pixel to the
/// right (so the last glyph is one pixel wider than its cell, and a glyph's stroke may spill into
/// the first column of the next cell).
#[allow(clippy::too_many_arguments)]
pub fn text_bold(
    canvas: &mut Canvas,
    font: &Font,
    x: i32,
    y: i32,
    bytes: &[u8],
    cell_w: i32,
    cell_h: i32,
    fg: u32,
    bg: Option<u32>,
) {
    let (fg, bg) = (fg & 0x00FF_FFFF, bg.map(|b| b & 0x00FF_FFFF));
    text_at(canvas, font, x as i64, y as i64, bytes, cell_w, cell_h, fg, bg);
    text_at(canvas, font, x as i64 + 1, y as i64, bytes, cell_w, cell_h, fg, None);
}
