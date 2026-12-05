//! The Task View's state and keys (M3), pure so the self-tests drive them without a screen. The
//! look is `gfx::ui::taskview` (the layout and drawing); `ui.rs` keeps one `TaskView` while the
//! view is open, draws it, hit-tests it and carries out what `key` answers; `run.rs` makes the
//! thumbnails.
//!
//! The view shows a strip of desktops and, below it, the windows of the chosen desktop as cards.
//! The keyboard is in the strip or in the grid; Tab moves between them (design section 6).

use crate::input::{Key, Named, MOD_SHIFT};
use alloc::vec::Vec;

/// A thumbnail: a picture of a window's client, `w` x `h` pixels.
pub struct Thumb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// What the pointer is over, for the close button and the hover look.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Over {
    Card(usize),
    Close(usize),
}

/// What a key asks the view's owner to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    /// Nothing, or only the view's own state changed (it is drawn again).
    None,
    /// Leave the Task View.
    Close,
    /// Go to desktop `d` (from 0) and leave.
    Go(usize),
    /// Make a new desktop, go to it and leave.
    New,
    /// Go to this window (its desktop too) and leave.
    Focus(u32),
    /// Close this window as Alt+Q does; the view stays.
    CloseWindow(u32),
    /// Remove desktop `d`.
    Remove(usize),
    /// Send window `id` to desktop `d` (from 0).
    Move(u32, usize),
    /// `D` and a number for a desktop that is not there: the number (from 1).
    NoDesktop(usize),
}

/// The open Task View.
pub struct TaskView {
    /// The desktop whose windows the grid shows.
    pub desk: usize,
    /// The keyboard is in the grid (else in the strip).
    pub grid: bool,
    /// The chosen card, and the chosen tile (the desktops, then the New tile).
    pub card: usize,
    pub tile: usize,
    /// The first tile and the first grid row shown (the strip and the grid scroll).
    pub first_tile: usize,
    pub first_row: usize,
    /// `D` was pressed: the next number sends the chosen window there.
    pub sending: bool,
    pub over: Option<Over>,
    /// The window whose card is being dragged (it moved at least a few pixels), and the tile it
    /// is over.
    pub drag: Option<u32>,
    pub drop: Option<usize>,
    /// The card and tile the scrolling last made sure to show (the wheel may move the view on).
    pub card_shown: usize,
    pub tile_shown: usize,
    /// The thumbnails, by window id; `None`: it could not be made (the card shows a
    /// placeholder). Only the cards on show have one.
    pub thumbs: Vec<(u32, Option<Thumb>)>,
    /// When the next thumbnail is made again (ticks), and which card is next.
    pub next_refresh: u64,
    pub rotate: usize,
}

impl TaskView {
    /// The view on desktop `current`, with the keyboard in the grid if that desktop has windows,
    /// on `focused` (its index among them) if it is one of them.
    pub fn new(current: usize, has_windows: bool, focused: Option<usize>) -> TaskView {
        TaskView {
            desk: current,
            grid: has_windows,
            card: focused.unwrap_or(0),
            tile: current,
            first_tile: 0,
            first_row: 0,
            sending: false,
            over: None,
            drag: None,
            drop: None,
            card_shown: usize::MAX,
            tile_shown: usize::MAX,
            thumbs: Vec::new(),
            next_refresh: 0,
            rotate: 0,
        }
    }

    /// Tiles in the strip: the desktops, and the New tile below eight.
    pub fn tiles(desktops: usize) -> usize {
        desktops + (desktops < super::MAX_DESKTOPS) as usize
    }

    /// Keeps the chosen card and tile inside what exists (windows close, desktops go).
    pub fn clamp(&mut self, desktops: usize, cards: usize) {
        self.desk = self.desk.min(desktops.saturating_sub(1));
        self.tile = self.tile.min(Self::tiles(desktops) - 1);
        self.card = self.card.min(cards.saturating_sub(1));
        if cards == 0 {
            self.grid = false;
            self.sending = false;
        }
    }

    /// The thumbnail made for window `id`, if any.
    pub fn thumb(&self, id: u32) -> Option<&Thumb> {
        self.thumbs.iter().find(|(i, _)| *i == id).and_then(|(_, t)| t.as_ref())
    }

    /// Whether card `i`'s close button shows: the pointer is over the card, or it is chosen
    /// with the keyboard in the grid.
    pub fn close_shown(&self, i: usize) -> bool {
        matches!(self.over, Some(Over::Card(c) | Over::Close(c)) if c == i) || (self.grid && self.card == i)
    }

    fn choose_tile(&mut self, tile: usize, desktops: usize) {
        self.tile = tile.min(Self::tiles(desktops) - 1);
        if self.tile < desktops {
            if self.desk != self.tile {
                self.first_row = 0;
                self.card = 0;
            }
            self.desk = self.tile;
        }
    }

    /// A key: moves the choice (`cards`: the ids of the windows on the chosen desktop; `cols`
    /// and `page`: the grid's columns and what a page holds) and says what else to do.
    pub fn key(&mut self, key: Key, desktops: usize, cards: &[u32], cols: usize, page: usize) -> Act {
        let n = cards.len();
        if self.sending {
            self.sending = false;
            return match key {
                Key::Char(c @ b'1'..=b'8') | Key::Alt(c @ b'1'..=b'8') => {
                    let d = (c - b'0') as usize;
                    match cards.get(self.card) {
                        Some(&id) if d <= desktops => Act::Move(id, d - 1),
                        Some(_) => Act::NoDesktop(d),
                        None => Act::None,
                    }
                }
                _ => Act::None,
            };
        }
        let cols = cols.max(1);
        match key {
            Key::Escape | Key::Close | Key::Alt(b'v' | b'V') => return Act::Close,
            Key::Combo { key: Named::Tab, mods } if mods == crate::input::MOD_WIN => return Act::Close,
            Key::Alt(b'n' | b'N') => return Act::New,
            Key::Alt(c @ b'1'..=b'9') => {
                let d = (c - b'0') as usize;
                return if d <= desktops { Act::Go(d - 1) } else { Act::NoDesktop(d) };
            }
            Key::Char(b'\t') | Key::Combo { key: Named::Tab, mods: MOD_SHIFT } => {
                if self.grid {
                    self.grid = false;
                    self.tile = self.desk;
                } else if n > 0 {
                    self.grid = true;
                    self.card = self.card.min(n - 1);
                }
                return Act::None;
            }
            _ => {}
        }
        if !self.grid {
            let tiles = Self::tiles(desktops);
            match key {
                Key::Left => self.choose_tile(self.tile.saturating_sub(1), desktops),
                Key::Right => self.choose_tile(self.tile + 1, desktops),
                Key::Home => self.choose_tile(0, desktops),
                Key::End => self.choose_tile(tiles - 1, desktops),
                Key::Down if n > 0 => {
                    self.grid = true;
                    self.card = self.card.min(n - 1);
                }
                Key::Enter => return if self.tile < desktops { Act::Go(self.tile) } else { Act::New },
                Key::Delete if self.tile < desktops && desktops > 1 => return Act::Remove(self.tile),
                _ => {}
            }
            return Act::None;
        }
        if n == 0 {
            self.grid = false;
            return Act::None;
        }
        let at = self.card.min(n - 1);
        match key {
            Key::Left => self.card = at.saturating_sub(1),
            Key::Right => self.card = (at + 1).min(n - 1),
            Key::Up if at < cols => {
                self.grid = false;
                self.tile = self.desk;
            }
            Key::Up => self.card = at - cols,
            Key::Down => {
                if at / cols < (n - 1) / cols {
                    self.card = (at + cols).min(n - 1);
                }
            }
            Key::Home => self.card = 0,
            Key::End => self.card = n - 1,
            Key::PageUp => self.card = at.saturating_sub(page.max(1)),
            Key::PageDown => self.card = (at + page.max(1)).min(n - 1),
            Key::Enter => return Act::Focus(cards[at]),
            Key::Delete => return Act::CloseWindow(cards[at]),
            Key::Char(b'd' | b'D') => self.sending = true,
            _ => {}
        }
        Act::None
    }
}
