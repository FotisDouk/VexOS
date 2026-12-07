//! The compositor: draws the desktop into a back buffer in RAM, only where something changed,
//! and copies those rectangles to the framebuffer.
//!
//! A frame (`Compositor::frame`): take the desk's damage list (at most 32 rectangles, merged by
//! `gfx::Damage`); paint each rectangle bottom to top (the wallpaper, then every visible window
//! that reaches into it: chrome by `ui.rs`, the client's text cells here, then the taskbar and
//! the desktop's controls), starting at the topmost window that covers the rectangle completely;
//! put the pointer into the back buffer, copy the rectangles out (`display::blit`, in strips of
//! rows under the display lock), and take the pointer out of the back buffer again. The
//! framebuffer is never read, and a frame is composed completely before any of it is copied,
//! so no half-drawn window is ever shown.
//!
//! Text cells are copied out of the console a row at a time (`Cells`), so the console lock is
//! held only for the copy, and their glyphs are drawn here with the display's own pixel mapping
//! (8x16 font, scaled by repeating pixels).

use super::geom::Frame;
use super::pointer::{self, Shape};
use super::ui::Ui;
use super::{Desk, Window};
use crate::display::{CursorShape, MAX_COLS};
use alloc::boxed::Box;
use alloc::vec::Vec;
use gfx::{Canvas, Damage, Rect};

/// Where the compositor gets text cells: `ConsoleCells` (the tasks' screens), or something
/// made up in the self-tests.
pub trait Cells {
    /// Copies cells of `row` of task `slot`'s screen from column `col` into `out`; returns how
    /// many there were.
    fn copy(&mut self, slot: usize, row: usize, col: usize, out: &mut [u16]) -> usize;

    /// True if task `slot`'s window has a pixel layer (which then holds the cells too).
    fn has_pixels(&mut self, _slot: usize) -> bool {
        false
    }

    /// Copies pixels of row `y` of the window's pixel layer from column `x` into `out`; returns
    /// how many there were.
    fn pixels(&mut self, _slot: usize, _x: usize, _y: usize, _out: &mut [u32]) -> usize {
        0
    }

    /// Copies pixels of row `y` of what the program in task `slot` last presented in its window
    /// `serial`, from column `x`, into `out`; returns how many there were.
    fn program(&mut self, _slot: usize, _serial: u32, _x: usize, _y: usize, _out: &mut [u32]) -> usize {
        0
    }
}

/// The tasks' screens (`console::copy_cells`).
pub struct ConsoleCells;

impl Cells for ConsoleCells {
    fn copy(&mut self, slot: usize, row: usize, col: usize, out: &mut [u16]) -> usize {
        crate::console::copy_cells(slot, row, col, out)
    }

    fn has_pixels(&mut self, slot: usize) -> bool {
        crate::console::has_surface(slot)
    }

    fn pixels(&mut self, slot: usize, x: usize, y: usize, out: &mut [u32]) -> usize {
        crate::console::copy_pixels(slot, x, y, out)
    }

    fn program(&mut self, slot: usize, serial: u32, x: usize, y: usize, out: &mut [u32]) -> usize {
        super::progwin::copy_row(slot, serial, x, y, out)
    }
}

/// What text is drawn with: the font, the cell size and its pixel mapping, the 16 colors.
pub struct Painter {
    /// The video BIOS's 8x16 font.
    pub font: Box<[u8; 4096]>,
    /// A text cell in pixels.
    pub cell: (i32, i32),
    /// The font column of each pixel column of a cell, and the font row of each pixel row.
    col_map: Vec<u8>,
    row_map: Vec<u8>,
    /// The 16 colors as 0x00RRGGBB.
    pub palette: [u32; 16],
    pub cursor: CursorShape,
    /// The UI scale in percent.
    pub scale: u32,
}

impl Painter {
    pub fn new(font: Box<[u8; 4096]>, cell: (i32, i32), palette: [[u8; 3]; 16], cursor: CursorShape, scale: u32) -> Painter {
        let mut p = Painter { font, cell: (0, 0), col_map: Vec::new(), row_map: Vec::new(), palette: [0; 16], cursor, scale };
        p.set_cell(cell);
        p.set_palette(palette);
        p
    }

    /// A new cell size: the same mapping as `display::Fb` (font pixel = pixel * 8 / width).
    pub fn set_cell(&mut self, (w, h): (i32, i32)) {
        let (w, h) = (w.clamp(1, 64), h.clamp(1, 128));
        self.cell = (w, h);
        self.col_map = (0..w).map(|x| (x * 8 / w).min(7) as u8).collect();
        self.row_map = (0..h).map(|y| (y * 16 / h).min(15) as u8).collect();
    }

    pub fn set_palette(&mut self, palette: [[u8; 3]; 16]) {
        self.palette = core::array::from_fn(|i| {
            let [r, g, b] = palette[i];
            (r as u32) << 16 | (g as u32) << 8 | b as u32
        });
    }

    /// The colors of a VGA color byte: (foreground, background).
    pub fn colors(&self, attr: u8) -> (u32, u32) {
        (self.palette[(attr & 0x0F) as usize], self.palette[(attr >> 4) as usize])
    }
}

/// Where `ui.rs` and the compositor draw while one damaged rectangle is painted: the back
/// buffer, clipped to that rectangle. Every coordinate is in screen pixels.
pub struct Target<'a> {
    buf: &'a mut [u32],
    pitch: usize,
    /// The rectangle being painted: nothing outside it changes.
    pub clip: Rect,
    pub p: &'a Painter,
}

impl<'a> Target<'a> {
    /// A target over `buf` (`pitch` pixels per row) that only changes `clip`, which must lie
    /// inside the buffer.
    pub fn new(buf: &'a mut [u32], pitch: usize, clip: Rect, p: &'a Painter) -> Target<'a> {
        let rows = buf.len() / pitch.max(1);
        let clip = clip.intersect(&Rect::new(0, 0, pitch as i32, rows as i32));
        Target { buf, pitch, clip, p }
    }

    /// The pixels of `r` that may be drawn: `r` clipped, as (x0, y0, x1, y1).
    fn area(&self, r: Rect) -> Option<(usize, usize, usize, usize)> {
        let r = r.intersect(&self.clip);
        (!r.is_empty()).then(|| (r.x as usize, r.y as usize, (r.x + r.w) as usize, (r.y + r.h) as usize))
    }

    pub fn fill(&mut self, r: Rect, rgb: u32) {
        let Some((x0, y0, x1, y1)) = self.area(r) else { return };
        for y in y0..y1 {
            self.buf[y * self.pitch + x0..y * self.pitch + x1].fill(rgb & 0x00FF_FFFF);
        }
    }

    /// A row of pixels with its left end at (`x`, `y`), clipped.
    pub fn put_row(&mut self, x: i32, y: i32, px: &[u32]) {
        let Some((x0, y0, x1, _)) = self.area(Rect::new(x, y, px.len() as i32, 1)) else { return };
        let from = (x0 as i32 - x) as usize;
        self.buf[y0 * self.pitch + x0..y0 * self.pitch + x1].copy_from_slice(&px[from..from + (x1 - x0)]);
    }

    /// Mixes `rgb` over `r` by `alpha`/256 (256: `rgb` only).
    pub fn blend(&mut self, r: Rect, rgb: u32, alpha: u32) {
        let Some((x0, y0, x1, y1)) = self.area(r) else { return };
        for y in y0..y1 {
            for px in &mut self.buf[y * self.pitch + x0..y * self.pitch + x1] {
                *px = gfx::blend(*px, rgb, alpha.min(255) as u8);
            }
        }
    }

    /// Darkens `r` by `amount`/256 (the design's hard shadows: 96).
    pub fn darken(&mut self, r: Rect, amount: u32) {
        self.blend(r, 0, amount);
    }

    /// A rectangle's outline, `width` pixels thick, inside `r`.
    pub fn outline(&mut self, r: Rect, width: i32, rgb: u32) {
        let w = width.min(r.w).min(r.h).max(0);
        self.fill(Rect::new(r.x, r.y, r.w, w), rgb);
        self.fill(Rect::new(r.x, r.y + r.h - w, r.w, w), rgb);
        self.fill(Rect::new(r.x, r.y + w, w, r.h - 2 * w), rgb);
        self.fill(Rect::new(r.x + r.w - w, r.y + w, w, r.h - 2 * w), rgb);
    }

    /// One text cell at (`x`, `y`): the glyph of the character byte in the colors of the color
    /// byte, with the cursor on it if asked.
    pub fn cell(&mut self, x: i32, y: i32, cell: u16, cursor: Option<CursorShape>) {
        let (cw, ch) = self.p.cell;
        let Some((x0, y0, x1, y1)) = self.area(Rect::new(x, y, cw, ch)) else { return };
        let (mut fg, mut bg) = self.p.colors((cell >> 8) as u8);
        if cursor == Some(CursorShape::Block) {
            core::mem::swap(&mut fg, &mut bg);
        }
        let underline = match cursor {
            Some(CursorShape::Underline) => ch - (ch / 8).max(2),
            _ => i32::MAX,
        };
        let glyph = &self.p.font[(cell as u8) as usize * 16..][..16];
        for py in y0..y1 {
            let gy = py as i32 - y;
            let bits = if gy >= underline { 0xFF } else { glyph[self.p.row_map[gy as usize] as usize] };
            let row = &mut self.buf[py * self.pitch..];
            for px in x0..x1 {
                let on = bits & (0x80 >> self.p.col_map[px - x as usize]) != 0;
                row[px] = if on { fg } else { bg };
            }
        }
    }

    /// The glyph of the character byte at (`x`, `y`) in `fg`, only its set pixels (what is under
    /// it stays): the eye wallpaper's characters.
    pub fn glyph(&mut self, x: i32, y: i32, ch: u8, fg: u32) {
        let (cw, chh) = self.p.cell;
        let Some((x0, y0, x1, y1)) = self.area(Rect::new(x, y, cw, chh)) else { return };
        let glyph = &self.p.font[ch as usize * 16..][..16];
        for py in y0..y1 {
            let bits = glyph[self.p.row_map[py as i32 as usize - y as usize] as usize];
            if bits == 0 {
                continue;
            }
            let row = &mut self.buf[py * self.pitch..];
            for px in x0..x1 {
                if bits & (0x80 >> self.p.col_map[px - x as usize]) != 0 {
                    row[px] = fg;
                }
            }
        }
    }

    /// Text in the 8x16 font at the cell size, from (`x`, `y`): set pixels in `fg`, the others
    /// in `bg` (`None` leaves them). Returns the x after the text.
    pub fn text(&mut self, x: i32, y: i32, bytes: &[u8], fg: u32, bg: Option<u32>) -> i32 {
        let (cw, ch) = self.p.cell;
        let mut cx = x;
        for &b in bytes {
            if cx >= self.clip.x + self.clip.w {
                break;
            }
            if cx + cw > self.clip.x {
                let Some((x0, y0, x1, y1)) = self.area(Rect::new(cx, y, cw, ch)) else {
                    cx += cw;
                    continue;
                };
                let glyph = &self.p.font[b as usize * 16..][..16];
                for py in y0..y1 {
                    let bits = glyph[self.p.row_map[(py as i32 - y) as usize] as usize];
                    let row = &mut self.buf[py * self.pitch..];
                    for px in x0..x1 {
                        if bits & (0x80 >> self.p.col_map[px - cx as usize]) != 0 {
                            row[px] = fg;
                        } else if let Some(bg) = bg {
                            row[px] = bg;
                        }
                    }
                }
            }
            cx += cw;
        }
        cx
    }

    /// A little picture: `rows` of characters, each drawn as a `dot` x `dot` square in the color
    /// `color` gives it (`None`: see-through), top left at (`x`, `y`).
    pub fn dots(&mut self, x: i32, y: i32, rows: &[&[u8]], dot: i32, color: impl Fn(u8) -> Option<u32>) {
        for (ry, row) in rows.iter().enumerate() {
            for (rx, &c) in row.iter().enumerate() {
                if let Some(rgb) = color(c) {
                    self.fill(Rect::new(x + rx as i32 * dot, y + ry as i32 * dot, dot, dot), rgb);
                }
            }
        }
    }

    #[allow(dead_code)]
    /// A `gfx::Canvas` over the clip rectangle, for the gfx drawing functions, and the screen
    /// position of its (0, 0): draw at (x - ox, y - oy).
    pub fn canvas(&mut self) -> Option<(Canvas<'_>, i32, i32)> {
        let c = self.clip;
        let start = c.y as usize * self.pitch + c.x as usize;
        let canvas = Canvas::new(&mut self.buf[start..], c.w as usize, c.h as usize, self.pitch)?;
        Some((canvas, c.x, c.y))
    }
}

/// The back buffer and everything a frame needs.
pub struct Compositor {
    pub w: usize,
    pub h: usize,
    back: Vec<u32>,
    pub p: Painter,
    /// One row of cells copied out of a screen.
    row: Vec<u16>,
    /// One row of a pixel window's layer.
    prow: Vec<u32>,
    /// The back buffer's pixels under the pointer while it is in there.
    under: Vec<u32>,
    /// The pointer as last copied out: where, which shape, and its box.
    pointer: Option<(i32, i32, Shape)>,
    pointer_box: Rect,
}

impl Compositor {
    /// A compositor for a `w` x `h` desktop, or `None` if the heap cannot hold the buffers.
    pub fn new(w: usize, h: usize, p: Painter) -> Option<Compositor> {
        let back = crate::heap::try_vec(w.checked_mul(h)?, 0u32)?;
        let row = crate::heap::try_vec(MAX_COLS, 0u16)?;
        let prow = crate::heap::try_vec(w, 0u32)?;
        // The largest pointer: 19 x 18 dots at 8 pixels.
        let under = crate::heap::try_vec(19 * 18 * 64, 0u32)?;
        Some(Compositor { w, h, back, p, row, prow, under, pointer: None, pointer_box: Rect::EMPTY })
    }

    /// A new desktop size: the back buffer is freed first (both may not fit at once), then
    /// made again. False if the heap cannot hold it (the compositor then has no buffer).
    pub fn resize(&mut self, w: usize, h: usize) -> bool {
        self.back = Vec::new();
        self.prow = Vec::new();
        self.pointer = None;
        self.pointer_box = Rect::EMPTY;
        let Some(back) = w.checked_mul(h).and_then(|n| crate::heap::try_vec(n, 0u32)) else {
            self.w = 0;
            self.h = 0;
            return false;
        };
        self.back = back;
        self.prow = crate::heap::try_vec(w, 0u32).unwrap_or_default();
        self.w = w;
        self.h = h;
        true
    }

    /// Draws what `win`'s client shows now (its cells, or its pixel layer) into `out`, `w` x `h`
    /// pixels, as it would look on the screen: for the thumbnails of the Task View and Alt+Tab,
    /// also of windows that are minimised or on another desktop (their pixel layers are brought up
    /// to date first by whoever calls this, `console::sync_pixels`). No cursor.
    pub fn render_client(&mut self, win: &Window, cells: &mut dyn Cells, out: &mut [u32], w: usize, h: usize) {
        if w == 0 || h == 0 || out.len() < w * h {
            return;
        }
        let r = Rect::new(0, 0, w as i32, h as i32);
        let f = Frame { outer: r, title: Rect::EMPTY, inner: r, client: r, line: Rect::EMPTY, border: 0, normal: false };
        let Compositor { p, row, prow, .. } = self;
        let mut t = Target::new(out, w, r, p);
        draw_client(&mut t, win, &f, false, cells, row, prow);
    }

    /// The whole back buffer (for the self-tests).
    #[allow(dead_code)]
    pub fn back(&self) -> &[u32] {
        &self.back
    }

    /// The pixel at (`x`, `y`) of the back buffer (for the self-tests).
    #[allow(dead_code)]
    pub fn pixel(&self, x: usize, y: usize) -> Option<u32> {
        (x < self.w && y < self.h).then(|| self.back[y * self.w + x])
    }

    /// Composes the desk's damage and hands each changed rectangle (x, y, w, h) of the back
    /// buffer (`pitch` = `w`) to `out`; `pointer` is where the pointer is and its shape, if it
    /// shows. Returns false if `out` refused a rectangle (the framebuffer changed): draw
    /// everything again for the new one.
    pub fn frame(
        &mut self,
        desk: &mut Desk,
        ui: &Ui,
        cells: &mut dyn Cells,
        pointer: Option<(i32, i32, Shape)>,
        out: &mut dyn FnMut(&[u32], usize, (usize, usize, usize, usize)) -> bool,
    ) -> bool {
        let screen = Rect::new(0, 0, self.w as i32, self.h as i32);
        if core::mem::take(&mut desk.changed) {
            ui.windows_changed(desk);
        }
        let mut rects = desk.damage;
        desk.damage.clear();
        rects.clip(screen);
        for r in rects.iter() {
            self.paint(*r, desk, ui, cells);
        }
        let new_box = match pointer {
            Some((x, y, shape)) => pointer::bounds(shape, x, y, self.p.scale).intersect(&screen),
            None => Rect::EMPTY,
        };
        let mut copies: Damage = rects;
        if pointer != self.pointer {
            copies.add(self.pointer_box);
            copies.add(new_box);
        }
        if copies.is_empty() {
            return true;
        }
        // The pointer goes into the back buffer for the copy, and out again after.
        let saved = self.save_under(new_box);
        if let Some((x, y, shape)) = pointer {
            self.draw_pointer(x, y, shape);
        }
        let mut ok = true;
        for r in copies.iter() {
            if !out(&self.back, self.w, (r.x as usize, r.y as usize, r.w as usize, r.h as usize)) {
                ok = false;
                break;
            }
        }
        if saved {
            self.restore_under(new_box);
        }
        self.pointer = pointer;
        self.pointer_box = new_box;
        if !ok {
            // Nothing of the old picture can be trusted.
            self.pointer = None;
            self.pointer_box = Rect::EMPTY;
        }
        ok
    }

    /// Puts `src` (`region`'s size) into the back buffer at `region` and copies that to the
    /// screen with the pointer, as `frame` does for a damaged rectangle: one frame of an effect
    /// (`effects.rs`). The caller composes the region again afterwards. False if `out` refused.
    pub fn present_region(
        &mut self,
        region: Rect,
        src: &[u32],
        pointer: Option<(i32, i32, Shape)>,
        out: &mut dyn FnMut(&[u32], usize, (usize, usize, usize, usize)) -> bool,
    ) -> bool {
        let screen = Rect::new(0, 0, self.w as i32, self.h as i32);
        let r = region.intersect(&screen);
        if r != region || src.len() < (r.w * r.h) as usize {
            return false;
        }
        for y in 0..r.h as usize {
            let to = (r.y as usize + y) * self.w + r.x as usize;
            self.back[to..to + r.w as usize].copy_from_slice(&src[y * r.w as usize..][..r.w as usize]);
        }
        let new_box = match pointer {
            Some((x, y, shape)) => pointer::bounds(shape, x, y, self.p.scale).intersect(&screen),
            None => Rect::EMPTY,
        };
        let mut copies = Damage::new();
        copies.add(r);
        if pointer != self.pointer {
            copies.add(self.pointer_box);
            copies.add(new_box);
        }
        let saved = self.save_under(new_box);
        if let Some((x, y, shape)) = pointer {
            self.draw_pointer(x, y, shape);
        }
        let mut ok = true;
        for c in copies.iter() {
            if !out(&self.back, self.w, (c.x as usize, c.y as usize, c.w as usize, c.h as usize)) {
                ok = false;
                break;
            }
        }
        if saved {
            self.restore_under(new_box);
        }
        self.pointer = if ok { pointer } else { None };
        self.pointer_box = if ok { new_box } else { Rect::EMPTY };
        ok
    }

    fn save_under(&mut self, b: Rect) -> bool {
        if b.is_empty() || (b.w * b.h) as usize > self.under.len() {
            return false;
        }
        for y in 0..b.h as usize {
            let from = (b.y as usize + y) * self.w + b.x as usize;
            self.under[y * b.w as usize..][..b.w as usize].copy_from_slice(&self.back[from..from + b.w as usize]);
        }
        true
    }

    fn restore_under(&mut self, b: Rect) {
        for y in 0..b.h as usize {
            let to = (b.y as usize + y) * self.w + b.x as usize;
            self.back[to..to + b.w as usize].copy_from_slice(&self.under[y * b.w as usize..][..b.w as usize]);
        }
    }

    fn draw_pointer(&mut self, x: i32, y: i32, shape: Shape) {
        let (rows, _) = pointer::image(shape);
        let b = pointer::bounds(shape, x, y, self.p.scale);
        let dot = pointer::dot(self.p.scale);
        let screen = Rect::new(0, 0, self.w as i32, self.h as i32);
        let mut t = Target::new(&mut self.back, self.w, screen, &self.p);
        t.dots(b.x, b.y, rows, dot, |c| match c {
            b'B' | b'K' => Some(0x000000),
            b'W' => Some(0xFFFFFF),
            _ => None,
        });
    }

    /// Paints one damaged rectangle.
    fn paint(&mut self, r: Rect, desk: &Desk, ui: &Ui, cells: &mut dyn Cells) {
        let m = &desk.m;
        let Compositor { back, p, row, prow, w, .. } = self;
        let mut t = Target::new(back, *w, r, p);
        // Start at the topmost window that hides everything below it here.
        let start = desk
            .windows
            .iter()
            .rposition(|win| desk.shown(win) && win.frame(m).outer.contains_rect(&t.clip));
        if start.is_none() {
            ui.draw_wallpaper(&mut t, desk);
        }
        for win in desk.windows.iter().skip(start.unwrap_or(0)).filter(|w| desk.shown(w)) {
            let f = win.frame(m);
            if !f.bounds(m).overlaps(&t.clip) {
                continue;
            }
            ui.draw_window(&mut t, desk, win, &f);
            draw_client(&mut t, win, &f, desk.focused == Some(win.id), cells, row, prow);
        }
        ui.draw_top(&mut t, desk);
    }
}

/// The blank cell a client shows where its screen has no cells (the shell's colors).
fn blank() -> u16 {
    crate::vga::cell(b' ', crate::theme::attr(crate::theme::Item::Shell))
}

/// A window's client: its screen's cells, the cursor if the window has the keyboard, and the
/// room between the cells and the frame.
fn draw_client(t: &mut Target, win: &Window, f: &Frame, focused: bool, cells: &mut dyn Cells, row_buf: &mut [u16], prow: &mut [u32]) {
    let c = f.client;
    let blank = blank();
    let (_, bg) = t.p.colors((blank >> 8) as u8);
    // The room right of and below whole cells (maximised and snapped windows) is the client's
    // background.
    let room = f.inner;
    t.fill(Rect::new(c.x + c.w, room.y, room.x + room.w - (c.x + c.w), room.h), bg);
    t.fill(Rect::new(room.x, c.y + c.h, c.x + c.w - room.x, room.y + room.h - (c.y + c.h)), bg);
    let vis = c.intersect(&t.clip);
    if vis.is_empty() {
        return;
    }
    // A program's window: what it presented, at the client's top left, black where it does not
    // reach (after a resize, until the program presents at the new size).
    if let Some(serial) = win.program {
        let n = (vis.w as usize).min(prow.len());
        let x0 = (vis.x - c.x) as usize;
        for y in (vis.y - c.y)..(vis.y + vis.h - c.y) {
            let got = cells.program(win.slot, serial, x0, y as usize, &mut prow[..n]);
            prow[got..n].fill(0);
            t.put_row(vis.x, c.y + y, &prow[..n]);
        }
        return;
    }
    // A pixel window: the layer holds the cells and the pixels, in the order they were drawn.
    // (With no row buffer, after a failed `resize`, its cells are drawn without its pixels.)
    if prow.len() >= vis.w as usize && cells.has_pixels(win.slot) {
        let n = vis.w as usize;
        let x0 = (vis.x - c.x) as usize;
        for y in (vis.y - c.y)..(vis.y + vis.h - c.y) {
            let got = cells.pixels(win.slot, x0, y as usize, &mut prow[..n]);
            prow[got..n].fill(bg);
            t.put_row(vis.x, c.y + y, &prow[..n]);
        }
        return;
    }
    let (cw, ch) = t.p.cell;
    let col0 = ((vis.x - c.x) / cw) as usize;
    let col1 = (((vis.x + vis.w - c.x) + cw - 1) / cw) as usize;
    let row0 = ((vis.y - c.y) / ch) as usize;
    let row1 = (((vis.y + vis.h - c.y) + ch - 1) / ch) as usize;
    let n = (col1 - col0).min(row_buf.len());
    let cursor = if focused { win.cursor } else { None };
    let shape = t.p.cursor;
    for row in row0..row1 {
        let got = cells.copy(win.slot, row, col0, &mut row_buf[..n]);
        for i in 0..col1 - col0 {
            let cell = if i < got { row_buf[i] } else { blank };
            let col = col0 + i;
            let mark = (cursor == Some((row, col))).then_some(shape);
            t.cell(c.x + col as i32 * cw, c.y + row as i32 * ch, cell, mark);
        }
    }
}
