//! Screens: grids of text cells, each a character byte and a color byte (the VGA text format).
//!
//! Every task draws into its own `Screen`, a copy of its cells in memory with its own cursor and
//! colors. Only the screen marked `on_hardware` (the one being shown) also writes through to the
//! display (`display.rs`): VGA text memory, or a graphics mode where the cells are drawn as pixels.
//! A screen is as large as the display's text grid (80x25 in VGA text mode, more in graphics
//! modes); `resize` follows a change of display mode. On the windowed desktop a screen is a
//! window's content instead: nothing writes through, and the screen keeps a list of the cells
//! that changed (`set_tracking`, `take_damage`) for the desktop to draw.

use crate::display;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

const BACKSPACE: u8 = 0x08;

/// Light gray on black: the serial terminal's own colors.
pub const DEFAULT_ATTR: u8 = (Color::Black as u8) << 4 | Color::LightGray as u8;

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Color {
    Black = 0,
    Blue = 1,
    Green = 2,
    Cyan = 3,
    Red = 4,
    Magenta = 5,
    Brown = 6,
    LightGray = 7,
    DarkGray = 8,
    LightBlue = 9,
    LightGreen = 10,
    LightCyan = 11,
    LightRed = 12,
    Pink = 13,
    Yellow = 14,
    White = 15,
}

impl Color {
    pub const ALL: [(&'static str, Color); 16] = [
        ("black", Color::Black),
        ("blue", Color::Blue),
        ("green", Color::Green),
        ("cyan", Color::Cyan),
        ("red", Color::Red),
        ("magenta", Color::Magenta),
        ("brown", Color::Brown),
        ("lightgray", Color::LightGray),
        ("darkgray", Color::DarkGray),
        ("lightblue", Color::LightBlue),
        ("lightgreen", Color::LightGreen),
        ("lightcyan", Color::LightCyan),
        ("lightred", Color::LightRed),
        ("pink", Color::Pink),
        ("yellow", Color::Yellow),
        ("white", Color::White),
    ];

    pub fn from_name(name: &str) -> Option<Color> {
        Self::ALL.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|&(_, c)| c)
    }

    pub fn from_index(index: u8) -> Color {
        Self::ALL[(index & 0x0F) as usize].1
    }

    pub fn name(self) -> &'static str {
        Self::ALL[self as usize].0
    }
}

/// The color byte for `fg` on `bg`.
pub const fn attr(fg: Color, bg: Color) -> u8 {
    (bg as u8) << 4 | fg as u8
}

pub const fn cell(byte: u8, attr: u8) -> u16 {
    (attr as u16) << 8 | byte as u16
}

/// A text screen in memory: cells, the output position, colors and the cursor.
#[derive(Clone)]
pub struct Screen {
    /// `width * height` cells. Empty for the boot screen until the heap exists: then the VGA
    /// text memory is the only copy.
    cells: Vec<u16>,
    width: usize,
    height: usize,
    row: usize,
    /// May be `width`: the row wraps when the next character comes.
    col: usize,
    attr: u8,
    /// Rows used by this screen: `height`, or one less while the desktop's taskbar takes the last.
    rows: usize,
    cursor_visible: bool,
    /// This screen is the one shown: every change is also made on the display.
    pub on_hardware: bool,
    /// The windowed desktop draws this screen: changed cells are noted in `dirty`.
    track: bool,
    /// Per row, the changed columns `start..end` packed as `start | end << 16` (0: none).
    dirty: Vec<u32>,
    /// Everything changed (or `dirty` could not be allocated).
    all_dirty: bool,
}

impl Screen {
    /// A screen without cells of its own, for the boot screen before the heap is set up: it
    /// writes straight to VGA text memory. `back` gives it cells later.
    pub const fn unbacked(width: usize, height: usize) -> Self {
        Self {
            cells: Vec::new(),
            width,
            height,
            row: 0,
            col: 0,
            attr: DEFAULT_ATTR,
            rows: height,
            cursor_visible: true,
            on_hardware: false,
            track: false,
            dirty: Vec::new(),
            all_dirty: false,
        }
    }

    /// A blank screen of `width` x `height` cells in colors `attr`.
    pub fn new(width: usize, height: usize, attr: u8) -> Self {
        Self {
            cells: vec![cell(b' ', attr); width * height],
            width,
            height,
            row: 0,
            col: 0,
            attr,
            rows: height,
            cursor_visible: true,
            on_hardware: false,
            track: false,
            dirty: Vec::new(),
            all_dirty: false,
        }
    }

    /// Like `new`, or `None` if the heap cannot hold the cells.
    pub fn try_new(width: usize, height: usize, attr: u8) -> Option<Self> {
        let cells = crate::heap::try_vec(width.checked_mul(height)?, cell(b' ', attr))?;
        Some(Self { cells, attr, ..Self::unbacked(width, height) })
    }

    /// Gives an unbacked screen cells, filled with what the text display shows now.
    pub fn back(&mut self) {
        if self.cells.is_empty() {
            let width = self.width;
            self.cells = (0..width * self.height).map(|i| display::text_cell(i / width, i % width)).collect();
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Changes the number of rows (the cells below are kept but not shown).
    pub fn set_rows(&mut self, rows: usize) {
        self.rows = rows.clamp(1, self.height);
        self.row = self.row.min(self.rows - 1);
        self.all_dirty = true;
    }

    /// Changes the size to `width` x `height` cells, of which `rows` are used. What the screen
    /// shows stays at the top left; if there are fewer rows, the top ones go, so the row with the
    /// output position stays on the screen. New cells are blank in the current colors. Returns
    /// false, changing nothing, if the heap cannot hold the new cells.
    pub fn resize(&mut self, width: usize, height: usize, rows: usize) -> bool {
        let (width, height) = (width.max(1), height.max(1));
        let rows = rows.clamp(1, height);
        if width == self.width && height == self.height {
            self.set_rows(rows);
            self.all_dirty = true;
            return true;
        }
        if !self.cells.is_empty() {
            let Some(mut cells) = width.checked_mul(height).and_then(|n| crate::heap::try_vec(n, cell(b' ', self.attr)))
            else {
                return false;
            };
            let skip = (self.row + 1).saturating_sub(rows);
            for row in 0..self.rows.saturating_sub(skip).min(rows) {
                let from = (row + skip) * self.width;
                let len = width.min(self.width);
                cells[row * width..row * width + len].copy_from_slice(&self.cells[from..from + len]);
            }
            self.cells = cells;
            self.row -= skip;
        }
        self.width = width;
        self.height = height;
        self.rows = rows;
        self.row = self.row.min(rows - 1);
        self.col = self.col.min(width);
        if self.track {
            self.dirty = crate::heap::try_vec(height, 0).unwrap_or_default();
        }
        self.all_dirty = true;
        true
    }

    pub fn set_color(&mut self, fg: Color, bg: Color) {
        self.attr = attr(fg, bg);
    }

    pub fn attr(&self) -> u8 {
        self.attr
    }

    pub fn set_attr(&mut self, attr: u8) {
        self.attr = attr;
    }

    pub fn cell(&self, row: usize, col: usize) -> u16 {
        match self.cells.get(row * self.width + col) {
            Some(&c) => c,
            None if self.cells.is_empty() => display::text_cell(row, col),
            None => cell(b' ', self.attr),
        }
    }

    /// Changes the colors `from` to `to` in every cell, and in the colors used from now on.
    pub fn recolor(&mut self, from: u8, to: u8) {
        for c in self.cells.iter_mut() {
            if (*c >> 8) as u8 == from {
                *c = cell(*c as u8, to);
            }
        }
        if self.attr == from {
            self.attr = to;
        }
        self.all_dirty = true;
    }

    // --- Damage, for the windowed desktop ---

    /// Turns the list of changed cells on (everything counts as changed at first) or off.
    pub fn set_tracking(&mut self, on: bool) {
        self.track = on;
        self.dirty = if on { crate::heap::try_vec(self.height, 0).unwrap_or_default() } else { Vec::new() };
        self.all_dirty = on;
    }

    fn mark(&mut self, row: usize, col: usize) {
        match self.dirty.get_mut(row) {
            Some(span) => {
                let (start, end) = ((*span & 0xFFFF) as usize, (*span >> 16) as usize);
                let (start, end) = if start >= end { (col, col + 1) } else { (start.min(col), end.max(col + 1)) };
                *span = start as u32 | (end as u32) << 16;
            }
            None => self.all_dirty = true,
        }
    }

    /// Hands every changed run of cells to `f` as (row, first column, end column) and forgets
    /// them. True if anything had changed.
    pub fn take_damage(&mut self, mut f: impl FnMut(usize, usize, usize)) -> bool {
        if self.all_dirty {
            self.all_dirty = false;
            self.dirty.fill(0);
            for row in 0..self.rows {
                f(row, 0, self.width);
            }
            return true;
        }
        let mut any = false;
        for (row, span) in self.dirty.iter_mut().enumerate() {
            let (start, end) = ((*span & 0xFFFF) as usize, (*span >> 16) as usize);
            if start < end && row < self.rows {
                f(row, start, end.min(self.width));
                any = true;
            }
            *span = 0;
        }
        any
    }

    /// Everything counts as changed (a pixel layer was made: it has to be drawn from the cells).
    /// Notes cells `start..end` of `row` as changed though they were not, so a pixel layer draws
    /// them again over what pixels put there.
    pub fn touch_cells(&mut self, row: usize, start: usize, end: usize) {
        if self.track && row < self.rows {
            for col in start..end.min(self.width) {
                self.mark(row, col);
            }
        }
    }

    pub fn mark_all_dirty(&mut self) {
        if self.track {
            self.all_dirty = true;
        }
    }

    /// Hands the changed run of cells of `row` to the caller as (first column, end column) and
    /// forgets it; row by row, so a pixel layer can be drawn from them in short steps. Call it
    /// for rows in order, `0..rows`, to take all the damage.
    pub fn take_damage_row(&mut self, row: usize) -> Option<(usize, usize)> {
        if row >= self.rows {
            return None;
        }
        if self.all_dirty {
            if self.dirty.len() >= self.rows {
                // Spread "everything" over the rows, then take them one by one.
                self.all_dirty = false;
                for span in self.dirty.iter_mut() {
                    *span = self.width as u32 * 0x1_0000;
                }
            } else {
                // No list of rows (the heap was full): every row counts until the last is taken.
                if row + 1 == self.rows {
                    self.all_dirty = false;
                }
                return Some((0, self.width));
            }
        }
        let span = self.dirty.get_mut(row)?;
        let (start, end) = ((*span & 0xFFFF) as usize, (*span >> 16) as usize);
        *span = 0;
        (start < end).then(|| (start, end.min(self.width)))
    }

    /// The size: (columns, rows used).
    pub fn grid(&self) -> (usize, usize) {
        (self.width, self.rows)
    }

    /// Copies cells of `row` from column `col` into `out` (as many as fit and exist); returns how
    /// many.
    pub fn copy_cells(&self, row: usize, col: usize, out: &mut [u16]) -> usize {
        if row >= self.rows || col >= self.width || self.cells.is_empty() {
            return 0;
        }
        let n = out.len().min(self.width - col);
        let start = row * self.width + col;
        out[..n].copy_from_slice(&self.cells[start..start + n]);
        n
    }

    pub fn position(&self) -> (usize, usize) {
        (self.row, self.col.min(self.width - 1))
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn set_cursor_visible(&mut self, visible: bool) {
        self.cursor_visible = visible;
        self.update_cursor();
    }

    /// The characters of one row, without colors (for the self-tests).
    pub fn row_bytes(&self, row: usize) -> Vec<u8> {
        (0..self.width).map(|col| self.cell(row, col) as u8).collect()
    }

    fn put(&mut self, row: usize, col: usize, cell: u16) {
        if let Some(c) = self.cells.get_mut(row * self.width + col) {
            let changed = *c != cell;
            *c = cell;
            if self.track && changed {
                self.mark(row, col);
            }
        }
        if self.on_hardware {
            display::put(row, col, cell);
        }
    }

    pub fn clear(&mut self) {
        for row in 0..self.rows {
            self.clear_row(row);
        }
        self.row = 0;
        self.col = 0;
        self.update_cursor();
    }

    /// Copies the whole screen and the cursor to the display.
    pub fn sync(&self) {
        if !self.cells.is_empty() {
            for row in 0..self.rows {
                display::put_row(row, &self.cells[row * self.width..(row + 1) * self.width]);
            }
        }
        self.update_cursor();
    }

    /// Fills one row with `text` (padded with blanks) in colors `attr`, without moving the
    /// output position. Bytes outside printable ASCII are shown as a block.
    pub fn write_row(&mut self, row: usize, text: &[u8], attr: u8) {
        if row >= self.rows {
            return;
        }
        for col in 0..self.width {
            let byte = match text.get(col) {
                Some(&b) if (0x20..0x7F).contains(&b) => b,
                Some(_) => 0xFE,
                None => b' ',
            };
            self.put(row, col, cell(byte, attr));
        }
    }

    /// Fills one row with colored pieces of text, padded with blanks in `pad_attr`. The bytes
    /// are shown as they are, so code page 437 symbols (box lines, blocks) can be used.
    pub fn write_spans(&mut self, row: usize, spans: &[(&[u8], u8)], pad_attr: u8) {
        if row >= self.rows {
            return;
        }
        let mut col = 0;
        for &(text, attr) in spans {
            for &b in text {
                if col < self.width {
                    self.put(row, col, cell(b, attr));
                    col += 1;
                }
            }
        }
        while col < self.width {
            self.put(row, col, cell(b' ', pad_attr));
            col += 1;
        }
    }

    /// Writes ready-made cells from column `col` of `row` on, cut at the right edge; the rest of
    /// the row stays as it is.
    pub fn write_cells_at(&mut self, row: usize, col: usize, cells: &[u16]) {
        if row >= self.rows {
            return;
        }
        for (i, &c) in cells.iter().enumerate().take(self.width.saturating_sub(col)) {
            self.put(row, col + i, c);
        }
    }

    /// Fills one row with ready-made cells (`char | attr << 8`), padded with blanks in
    /// `pad_attr`. For pictures drawn as colored half blocks.
    pub fn write_cells(&mut self, row: usize, cells: &[u16], pad_attr: u8) {
        if row >= self.rows {
            return;
        }
        for col in 0..self.width {
            self.put(row, col, cells.get(col).copied().unwrap_or(cell(b' ', pad_attr)));
        }
    }

    /// Moves the output position and the cursor.
    pub fn set_position(&mut self, row: usize, col: usize) {
        self.row = row.min(self.rows - 1);
        self.col = col.min(self.width - 1);
        self.update_cursor();
    }

    pub fn update_cursor(&self) {
        if self.on_hardware {
            let (row, col) = self.position();
            display::cursor(row, col, self.cursor_visible);
        }
    }

    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            b'\r' => self.col = 0,
            BACKSPACE => {
                if self.col > 0 {
                    self.col -= 1;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.width - 1;
                }
            }
            byte => {
                if self.col >= self.width {
                    self.new_line();
                }
                self.put(self.row, self.col, cell(byte, self.attr));
                self.col += 1;
            }
        }
    }

    fn new_line(&mut self) {
        self.col = 0;
        if self.row + 1 < self.rows {
            self.row += 1;
            return;
        }
        if self.cells.is_empty() {
            if self.on_hardware {
                display::scroll_text(self.rows, cell(b' ', self.attr));
            }
            return;
        }
        let end = self.rows * self.width;
        self.cells.copy_within(self.width..end, 0);
        self.all_dirty = true;
        let last = self.rows - 1;
        for col in 0..self.width {
            self.cells[last * self.width + col] = cell(b' ', self.attr);
        }
        if self.on_hardware {
            self.sync();
        }
    }

    fn clear_row(&mut self, row: usize) {
        for col in 0..self.width {
            self.put(row, col, cell(b' ', self.attr));
        }
    }
}

impl fmt::Write for Screen {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            match c {
                ' '..='~' | '\n' | '\r' | '\x08' => self.write_byte(c as u8),
                _ => self.write_byte(0xFE),
            }
        }
        self.update_cursor();
        Ok(())
    }
}
