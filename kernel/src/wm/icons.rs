//! The icons on the windowed desktop's wallpaper: the built-in Terminal, Files and Paint, then
//! the `/desktop` folder's files, in a grid filled column by column (`gfx::ui::deskicon` draws
//! them). Places moved by hand are saved in `/system/icons.cfg` as on the text desktop (same
//! ids, columns and rows of this grid).
//!
//! Pure apart from `load` and `save`: keys and mouse events become `home::Action`s for the
//! desktop to carry out, and every change reports the cells to draw again.

use crate::desktop::home::{self, Action, Icon, Kind, DESKTOP_DIR};
use crate::desktop::layout::{self, Place};
use crate::input::Key;
use crate::mouse::DoubleClick;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use kfs::FileType;

/// The pointer must move this far (pixels) with the button down before an icon is picked up.
const DRAG_PIXELS: i32 = 4;

/// The left button is down on an icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Drag {
    pub icon: usize,
    from: (i32, i32),
    /// Picked up: it follows the pointer to the cell under it (`to`).
    pub picked: bool,
    pub to: Option<(usize, usize)>,
}

pub struct Icons {
    pub list: Vec<Icon>,
    saved: Vec<Place>,
    /// The cell (column, row) of each icon in `grid`.
    pub pos: Vec<(usize, usize)>,
    pub grid: (usize, usize),
    pub selected: usize,
    /// Moving by keys: every icon's cell before the move (Esc puts them back).
    moving: Option<Vec<(usize, usize)>>,
    pub drag: Option<Drag>,
    clicks: DoubleClick,
}

impl Icons {
    pub fn new() -> Icons {
        Icons { list: Vec::new(), saved: Vec::new(), pos: Vec::new(), grid: (0, 0), selected: 0, moving: None, drag: None, clicks: DoubleClick::new() }
    }

    /// Reads `/desktop` and the saved places (on an error only the built-in icons show).
    pub fn load(&mut self) {
        let entries = crate::fs::with(|fs| fs.read_dir(DESKTOP_DIR)).unwrap_or_default();
        let icons = home::icons_for(DESKTOP_DIR, entries);
        self.set(icons, layout::load(DESKTOP_DIR));
    }

    /// Shows `list` with the `saved` places (keeps the chosen icon by name).
    pub fn set(&mut self, list: Vec<Icon>, saved: Vec<Place>) {
        let chosen = self.list.get(self.selected).map(|i| i.name.clone());
        self.list = list;
        self.saved = saved;
        self.moving = None;
        self.drag = None;
        self.selected = chosen.and_then(|n| self.list.iter().position(|i| i.name == n)).unwrap_or(0);
        self.arrange();
    }

    /// A new grid size (columns, rows).
    pub fn set_grid(&mut self, grid: (usize, usize)) {
        if grid != self.grid {
            self.grid = grid;
            self.moving = None;
            self.drag = None;
            self.arrange();
        }
    }

    /// Every icon gets a cell: its saved place if that is free and on the grid, else the first
    /// free cell, column by column.
    fn arrange(&mut self) {
        let (cols, rows) = (self.grid.0.max(1), self.grid.1.max(1));
        let mut taken = BTreeSet::new();
        let mut pos: Vec<Option<(usize, usize)>> = vec![None; self.list.len()];
        for (i, icon) in self.list.iter().enumerate() {
            let id = icon.id();
            if let Some(p) = self.saved.iter().find(|p| p.id == id) {
                if p.col < cols && p.row < rows && taken.insert((p.col, p.row)) {
                    pos[i] = Some((p.col, p.row));
                }
            }
        }
        let mut next = 0;
        for p in pos.iter_mut().filter(|p| p.is_none()) {
            loop {
                // past the grid's last cell icons go on in further columns (off the screen)
                let cell = (next / rows, next % rows);
                next += 1;
                if taken.insert(cell) {
                    *p = Some(cell);
                    break;
                }
            }
        }
        self.pos = pos.into_iter().flatten().collect();
    }

    /// The icon in cell (`col`, `row`).
    pub fn at(&self, col: usize, row: usize) -> Option<usize> {
        self.pos.iter().position(|&p| p == (col, row))
    }

    /// Every icon's place, as `icons.cfg` keeps them.
    fn places(&self) -> Vec<Place> {
        self.list.iter().zip(&self.pos).map(|(i, &(col, row))| Place { id: i.id(), col, row }).collect()
    }

    /// The nearest icon from the chosen one in a direction (`dx`, `dy` of -1, 0 or 1).
    fn nearest(&self, dx: i32, dy: i32) -> Option<usize> {
        let &(c, r) = self.pos.get(self.selected)?;
        let (c, r) = (c as i32, r as i32);
        (0..self.pos.len())
            .filter(|&i| {
                let (ic, ir) = (self.pos[i].0 as i32, self.pos[i].1 as i32);
                (dx != 0 && (ic - c) * dx > 0) || (dy != 0 && (ir - r) * dy > 0)
            })
            .min_by_key(|&i| {
                let (ic, ir) = (self.pos[i].0 as i32, self.pos[i].1 as i32);
                let (along, across) = if dx != 0 { ((ic - c).abs(), (ir - r).abs()) } else { ((ir - r).abs(), (ic - c).abs()) };
                (along, across, ic, ir)
            })
    }

    pub fn path(&self, i: usize) -> String {
        kfs::resolve(DESKTOP_DIR, &self.list[i].name)
    }

    /// What opening icon `i` does.
    pub fn open(&self, i: usize) -> Action {
        let Some(icon) = self.list.get(i) else { return Action::None };
        match icon.kind {
            Kind::Terminal => Action::NewTerminal,
            Kind::Files => Action::Enter(String::from("/")),
            Kind::Paint => Action::Paint(None),
            Kind::Up => Action::Enter(String::from("/")),
            Kind::File(FileType::Dir) => Action::Enter(self.path(i)),
            Kind::File(_) => Action::Open(self.path(i)),
        }
    }

    /// Icons are being moved by keys (`M`).
    pub fn is_moving(&self) -> bool {
        self.moving.is_some()
    }

    /// A key while the icons have the keyboard. Returns what to do and whether anything shown
    /// changed.
    pub fn key(&mut self, key: Key) -> (Action, bool) {
        if self.list.is_empty() {
            return (if matches!(key, Key::Char(b't' | b'T')) { Action::NewTerminal } else { Action::None }, false);
        }
        if let Some(before) = &self.moving {
            let (dx, dy) = match key {
                Key::Left => (-1, 0),
                Key::Right => (1, 0),
                Key::Up => (0, -1),
                Key::Down => (0, 1),
                Key::Enter | Key::Char(b'm' | b'M') => {
                    self.moving = None;
                    self.saved = self.places();
                    return (Action::SaveLayout(self.saved.clone()), true);
                }
                Key::Escape | Key::Close => {
                    self.pos = before.clone();
                    self.moving = None;
                    return (Action::None, true);
                }
                _ => return (Action::None, false),
            };
            let (c, r) = self.pos[self.selected];
            let (nc, nr) = (c as i32 + dx, r as i32 + dy);
            if nc < 0 || nr < 0 || nc as usize >= self.grid.0 || nr as usize >= self.grid.1 {
                return (Action::None, false);
            }
            self.put(self.selected, (nc as usize, nr as usize));
            return (Action::None, true);
        }
        let old = self.selected;
        let step = |s: &mut Self, dx, dy| {
            if let Some(i) = s.nearest(dx, dy) {
                s.selected = i;
            }
        };
        match key {
            Key::Left => step(self, -1, 0),
            Key::Right => step(self, 1, 0),
            Key::Up => step(self, 0, -1),
            Key::Down => step(self, 0, 1),
            Key::Home => self.selected = 0,
            Key::End => self.selected = self.list.len() - 1,
            Key::Enter => return (self.open(self.selected), false),
            Key::Char(b'e' | b'E') => {
                return match self.list[self.selected].kind {
                    Kind::File(t) if t != FileType::Dir => (Action::Edit(self.path(self.selected)), false),
                    _ => (Action::None, false),
                }
            }
            Key::Char(b'p' | b'P') => {
                let i = self.selected;
                let picture = matches!(self.list[i].kind, Kind::File(FileType::Image)).then(|| self.path(i));
                return (Action::Paint(picture), false);
            }
            Key::Char(b't' | b'T') => return (Action::NewTerminal, false),
            Key::Char(b'r' | b'R') => return (Action::Enter(String::from(DESKTOP_DIR)), true),
            Key::Char(b'm' | b'M') => {
                self.moving = Some(self.pos.clone());
                return (Action::None, true);
            }
            Key::Char(b'a' | b'A') => {
                self.saved.clear();
                self.arrange();
                return (Action::SaveLayout(Vec::new()), true);
            }
            _ => return (Action::None, false),
        }
        (Action::None, self.selected != old)
    }

    /// Puts icon `i` in `cell`; an icon already there takes `i`'s old cell.
    fn put(&mut self, i: usize, cell: (usize, usize)) {
        let old = self.pos[i];
        if let Some(other) = self.at(cell.0, cell.1) {
            self.pos[other] = old;
        }
        self.pos[i] = cell;
    }

    /// The left button went down on icon `i` at (`x`, `y`), at tick `now`: chooses it, and a
    /// second press soon after opens it.
    pub fn press(&mut self, i: usize, x: i32, y: i32, now: u64) -> Action {
        if i >= self.list.len() {
            return Action::None;
        }
        self.moving = None;
        self.selected = i;
        if self.clicks.press(i, now) {
            self.drag = None;
            return self.open(i);
        }
        self.drag = Some(Drag { icon: i, from: (x, y), picked: false, to: None });
        Action::None
    }

    /// The pointer moved with the button down; `cell` is the grid cell under it. True if the
    /// picture changed.
    pub fn drag_to(&mut self, x: i32, y: i32, cell: Option<(usize, usize)>) -> bool {
        let Some(mut d) = self.drag else { return false };
        if !d.picked {
            let (dx, dy) = (x - d.from.0, y - d.from.1);
            if dx * dx + dy * dy < DRAG_PIXELS * DRAG_PIXELS {
                return false;
            }
            d.picked = true;
            self.clicks.reset();
        }
        let changed = d.to != cell || !self.drag.is_some_and(|o| o.picked);
        d.to = cell;
        self.drag = Some(d);
        changed
    }

    /// Esc during a drag: the icon stays where it was and the release does nothing. Returns the
    /// drag that was cancelled (to redraw its cells).
    pub fn cancel_drag(&mut self) -> Option<Drag> {
        self.drag.take()
    }

    /// The button was let go: a picked-up icon goes to the cell under the pointer (an icon
    /// there takes its old cell) and the places are saved; off the grid nothing moves.
    pub fn release(&mut self) -> Action {
        let Some(d) = self.drag.take() else { return Action::None };
        match (d.picked, d.to) {
            (true, Some(cell)) if cell != self.pos[d.icon] => {
                self.put(d.icon, cell);
                self.saved = self.places();
                Action::SaveLayout(self.saved.clone())
            }
            _ => Action::None,
        }
    }

    /// Saves the places (`SaveLayout`; none: back to the automatic order).
    pub fn save(places: &[Place]) -> Result<(), String> {
        layout::save(DESKTOP_DIR, places).map_err(|e| alloc::format!("icons: {e}"))
    }
}

/// The icon art for a desktop icon.
pub fn art(icon: &Icon) -> gfx::ui::Icon {
    use gfx::ui::Icon as A;
    match icon.kind {
        Kind::Terminal => A::TERMINAL,
        Kind::Files => A::FILES,
        Kind::Paint => A::PAINT,
        Kind::Up => A { shape: gfx::ui::art::Shape::Folder, color: gfx::ui::IconColor::Up },
        Kind::File(t) => file_art(t),
    }
}

/// The icon of a file type.
pub fn file_art(t: FileType) -> gfx::ui::Icon {
    use gfx::ui::Icon as A;
    match t {
        FileType::Dir => A::FOLDER,
        FileType::Text => A::TEXT,
        FileType::Asm => A::ASM,
        FileType::Exe => A::VEX,
        FileType::Script => A::SCRIPT,
        FileType::Kernel => A::SYS,
        FileType::Boot => A::BOOT,
        FileType::Raw => A::RAW,
        FileType::Image => A::PICTURE,
        FileType::Model => A::MODEL,
    }
}
