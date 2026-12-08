//! The eye wallpaper's layer (`theme wallpaper eye`): `gfx::ui::eye` made into pictures on the
//! work area's grid of text cells, the cells that changed damaged so only they are painted
//! again, and drawn under the windows by `Ui::draw_wallpaper`.

use super::compose::Target;
use super::Desk;
use gfx::ui::eye::{add, Eye, EyeColors, FRAME_MS};
use gfx::Rect;

pub struct EyeLayer {
    eye: Eye,
    colors: EyeColors,
    cell: (i32, i32),
    /// The work area it was made for, and where the grid starts in it (centred).
    work: Rect,
    origin: (i32, i32),
    next: u64,
    last_pointer: (i32, i32),
}

impl EyeLayer {
    /// The eye for `work` with text cells of `cell` pixels; `None` if the work area is too
    /// small or the memory is not there.
    pub fn new(work: Rect, cell: (i32, i32), colors: EyeColors, seed: u32) -> Option<EyeLayer> {
        if cell.0 <= 0 || cell.1 <= 0 || work.w < cell.0 * 8 || work.h < cell.1 * 4 {
            return None;
        }
        let (cols, rows) = ((work.w / cell.0) as usize, (work.h / cell.1) as usize);
        let mut eye = Eye::new(seed);
        if !eye.resize(cols, rows) {
            return None;
        }
        let origin = (work.x + (work.w - cols as i32 * cell.0) / 2, work.y + (work.h - rows as i32 * cell.1) / 2);
        Some(EyeLayer { eye, colors, cell, work, origin, next: 0, last_pointer: (-1, -1) })
    }

    /// Whether this layer is still right for the work area, cell size and colours.
    pub fn fits(&self, work: Rect, cell: (i32, i32), colors: &EyeColors) -> bool {
        self.work == work && self.cell == cell && self.colors == *colors
    }

    fn last_ms(&self) -> u64 {
        self.next.saturating_sub(FRAME_MS)
    }

    /// A click on the wallpaper at pixel (`x`, `y`).
    pub fn click(&mut self, x: i32, y: i32) {
        let now = self.last_ms();
        let gx = (x - self.origin.0) as i64 * 1000 / self.cell.0 as i64;
        let gy = (y - self.origin.1) as i64 * 2000 / self.cell.1 as i64;
        self.eye.click(now, gx, gy);
        self.next = 0;
    }

    /// Moves the eye on to `now_ms` (when a picture is due), looking at the pointer, and damages
    /// the cells that changed.
    pub fn step(&mut self, desk: &mut Desk, now_ms: u64, pointer: (i32, i32)) {
        if now_ms < self.next {
            return;
        }
        self.next = now_ms + FRAME_MS;
        let (hw, hh) = ((self.work.w / 2).max(1) as i64, (self.work.h / 2).max(1) as i64);
        let look = (
            (pointer.0 - (self.work.x + self.work.w / 2)) as i64 * 1000 / hw,
            (pointer.1 - (self.work.y + self.work.h / 2)) as i64 * 1000 / hh,
        );
        if pointer != self.last_pointer {
            self.last_pointer = pointer;
            self.eye.wake(now_ms);
        }
        self.eye.advance(now_ms, Some(look));
        let (cw, ch, ox, oy) = (self.cell.0, self.cell.1, self.origin.0, self.origin.1);
        self.eye.render(&self.colors, now_ms, &mut |col, row, len| {
            desk.damage(Rect::new(ox + col as i32 * cw, oy + row as i32 * ch, len as i32 * cw, ch));
        });
    }

    /// Draws the cells that touch the target's clip rectangle, over the desktop's colour
    /// `under` (already there).
    pub fn draw(&self, t: &mut Target, under: u32) {
        let (cw, ch) = self.cell;
        let clip = t.clip;
        let c0 = ((clip.x - self.origin.0) / cw).max(0) as usize;
        let r0 = ((clip.y - self.origin.1) / ch).max(0) as usize;
        let c1 = ((((clip.right() as i32) - self.origin.0 + cw - 1) / cw).max(0) as usize).min(self.eye.cols());
        let r1 = ((((clip.bottom() as i32) - self.origin.1 + ch - 1) / ch).max(0) as usize).min(self.eye.rows());
        for row in r0..r1 {
            for col in c0..c1 {
                let cell = self.eye.cell(col, row);
                let (x, y) = (self.origin.0 + col as i32 * cw, self.origin.1 + row as i32 * ch);
                // the glow behind the character (light on the desktop's colour), then the character
                if cell.bg != 0 {
                    t.fill(Rect::new(x, y, cw, ch), add(under, cell.bg));
                }
                if cell.ch > b' ' {
                    t.glyph(x, y, cell.ch, cell.fg);
                }
            }
        }
    }
}
