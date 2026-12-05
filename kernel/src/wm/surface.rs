//! The pixel layer of a pixel window (`gview`, paint, the Files window's icons).
//!
//! A window's client is whole text cells, so its pixel layer is exactly its screen's grid times
//! the cell size, in client pixels (0, 0 = the client's top left). The layer holds everything the
//! window shows: the screen's cells are drawn into it (`draw_cells`, from the damage the screen
//! notes) and the app's pixels over them (`put`, `fill`), in the order they happen, so the last
//! writer of a pixel wins as it does on the display in a graphics mode ("cells first, then
//! pixels"). The compositor copies the layer instead of drawing the cells (`console::sync_pixels`
//! and `console::copy_pixels`). Pure apart from the font and palette it is made with, so
//! `wm::selftest` drives it on the heap.

use super::compose::{Painter, Target};
use crate::{display, heap, theme};
use alloc::vec::Vec;
use gfx::Rect;

/// The largest layer (a side, in pixels): the renderer's limit.
const MAX_SIDE: usize = 16384;

pub struct Surface {
    pub w: usize,
    pub h: usize,
    px: Vec<u32>,
    p: Painter,
    /// `display::generation` it was made for: a new mode or theme makes a new layer.
    pub made_for: u64,
    /// What changed since the compositor last took it (client pixels).
    dirty: Rect,
}

/// `a` and `b` as one rectangle, either of which may be empty.
fn join(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        b
    } else if b.is_empty() {
        a
    } else {
        a.union(&b)
    }
}

impl Surface {
    /// A layer for a screen of `cols` x `rows` cells at the display's cell size and colors, or
    /// `None` if it would be too big, there is no font, or the heap cannot hold it and still
    /// keep `picture::fits`' reserve (the layer is a want, the rest of the system's small
    /// allocations are needs). Everything starts as changed.
    pub fn new(cols: usize, rows: usize) -> Option<Surface> {
        // The generation first: whatever is read after it is at least that new, so a layer
        // that a mode or theme change overtakes is always seen as out of date (`made_for`).
        let made_for = display::generation();
        let cell = display::cell_px();
        let (w, h) = (cols.checked_mul(cell.0)?, rows.checked_mul(cell.1)?);
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let n = w.checked_mul(h)?;
        if !crate::picture::fits(n.checked_mul(4)?) {
            return None;
        }
        // The small parts before the big one, so these never meet a heap the pixels just filled.
        let font = display::font_box()?;
        let p = Painter::new(font, (cell.0 as i32, cell.1 as i32), display::palette(), theme::current().cursor, 100);
        let px = heap::try_vec(n, 0u32)?;
        Some(Surface { w, h, px, p, made_for, dirty: Rect::new(0, 0, w as i32, h as i32) })
    }

    /// The cell size it was made for, in pixels.
    pub fn cell(&self) -> (usize, usize) {
        (self.p.cell.0 as usize, self.p.cell.1 as usize)
    }

    /// A layer made from a font and a palette given (for the self-tests, which must not depend
    /// on the display).
    #[allow(dead_code)]
    pub fn with_painter(cols: usize, rows: usize, p: Painter) -> Option<Surface> {
        let (cw, ch) = (p.cell.0 as usize, p.cell.1 as usize);
        let (w, h) = (cols.checked_mul(cw)?, rows.checked_mul(ch)?);
        let px = heap::try_vec(w.checked_mul(h)?, 0u32)?;
        Some(Surface { w, h, px, p, made_for: 0, dirty: Rect::new(0, 0, w as i32, h as i32) })
    }

    fn note(&mut self, r: Rect) {
        self.dirty = join(self.dirty, r);
    }

    /// Draws cells `cells` of text row `row`, starting at column `col`.
    pub fn draw_cells(&mut self, row: usize, col: usize, cells: &[u16]) {
        let (cw, ch) = self.p.cell;
        let (w, h) = (self.w, self.h);
        let Surface { px, p, .. } = self;
        let mut t = Target::new(px, w, Rect::new(0, 0, w as i32, h as i32), p);
        for (i, &c) in cells.iter().enumerate() {
            t.cell((col + i) as i32 * cw, row as i32 * ch, c, None);
        }
        let r = Rect::new(col as i32 * cw, row as i32 * ch, cells.len() as i32 * cw, ch).intersect(&Rect::new(0, 0, w as i32, h as i32));
        if !r.is_empty() {
            self.note(r);
        }
    }

    /// Puts a row of 0x00RRGGBB pixels at (`x`, `y`), clipped to the layer.
    pub fn put(&mut self, x: usize, y: usize, rgb: &[u32]) {
        if y >= self.h || x >= self.w {
            return;
        }
        let n = rgb.len().min(self.w - x);
        let at = y * self.w + x;
        for (d, s) in self.px[at..at + n].iter_mut().zip(rgb) {
            *d = s & 0x00FF_FFFF;
        }
        self.note(Rect::new(x as i32, y as i32, n as i32, 1));
    }

    /// Fills a rectangle with one color, clipped to the layer.
    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: u32) {
        let (x1, y1) = (x.saturating_add(w).min(self.w), y.saturating_add(h).min(self.h));
        if x >= x1 || y >= y1 {
            return;
        }
        for line in y..y1 {
            self.px[line * self.w + x..line * self.w + x1].fill(rgb & 0x00FF_FFFF);
        }
        self.note(Rect::new(x as i32, y as i32, (x1 - x) as i32, (y1 - y) as i32));
    }

    /// Copies up to `out.len()` pixels of row `y` from column `x`; returns how many.
    pub fn copy_row(&self, x: usize, y: usize, out: &mut [u32]) -> usize {
        if y >= self.h || x >= self.w {
            return 0;
        }
        let n = out.len().min(self.w - x);
        let at = y * self.w + x;
        out[..n].copy_from_slice(&self.px[at..at + n]);
        n
    }

    /// The pixel at (`x`, `y`) (for the self-tests).
    #[allow(dead_code)]
    pub fn pixel(&self, x: usize, y: usize) -> Option<u32> {
        (x < self.w && y < self.h).then(|| self.px[y * self.w + x])
    }

    /// What changed since the last call (empty: nothing), and forgets it.
    pub fn take_dirty(&mut self) -> Rect {
        core::mem::replace(&mut self.dirty, Rect::EMPTY)
    }
}
