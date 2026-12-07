//! The Files window (M2): a list of one folder with a path bar, the columns Name, Type and Size,
//! and a status bar, drawn on the window's cell grid with the type icons as pixels over the first
//! two cells of each row.
//!
//! ```text
//! [<- Back] [^ Up] /pictures                       <- row 0: path bar
//!    Name                         Type        Size  <- row 1: header
//! [] colors.bmp                   Picture     1 KiB <- the list (the last column scrolls)
//! 4 items                             Free: 41.2 MiB   <- last row: status, or a question
//! ```
//!
//! `Files::handle` and `Files::mouse` turn keys and mouse events into `Act`s without touching
//! the disk or the screen, so the self-tests drive them; `Files::cells` makes a row of cells from
//! the state; `run` is the window's task: it loads folders, does what an `Act` asks for and draws.
//! A context menu (right click, `C`, the Menu key or Shift+F10) is the desktop's own: the window
//! asks for it (`wm::Request::FilesMenu`) and the entry picked comes back as the key it stands
//! for, so every menu entry is also a key of this window.

use super::launch;
use crate::input::{self, Key, Named, MOD_ALT, MOD_SHIFT};
use crate::mouse::{self, Action as MouseAction, Button, DoubleClick};
use crate::theme::{self, Item};
use crate::{console, fs, pit, task, vga};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use kfs::{FileType, Info};

/// Columns of the Type and Size fields.
const TYPE_W: usize = 10;
const SIZE_W: usize = 10;
/// The path bar's buttons and where the path starts.
const BACK: &str = "[<- Back]";
const UP: &str = "[^ Up]";
const PATH_X: usize = BACK.len() + 1 + UP.len() + 1;
/// Code page 437 scroll column glyphs (design 5.1).
const ARROW_UP: u8 = 0x1E;
const ARROW_DOWN: u8 = 0x1F;
const TRACK: u8 = 0xB0;
const THUMB: u8 = 0xDB;
/// The list starts at this row.
const LIST_TOP: usize = 2;

/// One line of the list.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub name: String,
    pub kind: FileType,
    pub size: u32,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == FileType::Dir
    }
}

/// The Type column's word for a file type.
pub fn type_label(t: FileType) -> &'static str {
    match t {
        FileType::Dir => "Folder",
        FileType::Text => "Text",
        FileType::Asm => "Assembly",
        FileType::Exe => "Program",
        FileType::Script => "Script",
        FileType::Kernel => "System",
        FileType::Boot => "Boot",
        FileType::Raw => "Raw",
        FileType::Image => "Picture",
        FileType::Model => "Model",
    }
}

/// The Size column: `312 B`, `48 KiB`, `2.2 MiB` (a folder has none).
pub fn size_text(size: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;
    let tenths = |n: u64, unit: u64| {
        let t = n * 10 / unit;
        format!("{}.{}", t / 10, t % 10)
    };
    if size < KIB {
        format!("{size} B")
    } else if size < MIB {
        format!("{} KiB", size / KIB)
    } else if size < GIB {
        format!("{} MiB", tenths(size, MIB))
    } else {
        format!("{} GiB", tenths(size, GIB))
    }
}

/// Entries in the order of the list: folders first, then by name (capitals do not count).
pub fn sorted(infos: Vec<Info>) -> Vec<Entry> {
    let mut list: Vec<Entry> = infos.into_iter().map(|i| Entry { kind: i.file_type(), size: i.size(), name: i.name }).collect();
    list.sort_by(|a, b| {
        b.is_dir().cmp(&a.is_dir()).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())).then_with(|| a.name.cmp(&b.name))
    });
    list
}

/// What the window is asking the user, on its status row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Prompt {
    /// `N`: the new name of `from` (a name in this folder, or a path, as `mv` takes it).
    Rename { from: String, text: String },
    /// `K`: the name of a new folder.
    NewFolder { text: String },
    /// Delete: `y` does it. `boot`: the file is needed to boot this disk.
    Delete { name: String, dir: bool, boot: bool },
}

/// What a key or click asks the window to do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Act {
    None,
    /// Show this folder (it goes on the Back list).
    Enter(String),
    /// Back: show this folder (choosing this name in it) without adding to the Back list.
    Back(String, String),
    /// Open a file as the manual says (programs run, text in the editor, pictures in `gview`).
    Open(String),
    /// `E`: open in an editor (text for text types, hex for the rest).
    Edit(String),
    EditText(String),
    EditHex(String),
    /// `P`: paint, on this picture or blank.
    Paint(Option<String>),
    /// Set this picture as the wallpaper.
    Wallpaper(String),
    /// The context menu: at the pointer's (row, column) cell, or at the chosen row.
    Menu(Option<(usize, usize)>),
    /// Rename `from` to `to` (both absolute).
    Rename(String, String),
    Mkdir(String),
    Delete(String),
    Refresh,
    Close,
}

/// What is at a cell of the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Nothing,
    Back,
    Up,
    Row(usize),
    ScrollUp,
    ScrollDown,
    /// The scroll track above (-1) or below (1) the thumb.
    Track(i32),
}

/// The attributes the window is drawn in (from the theme's content items).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Looks {
    pub bar: u8,
    pub content: u8,
    pub selected: u8,
    pub dim: u8,
}

impl Looks {
    pub fn current() -> Looks {
        let bar = theme::attr(Item::Window);
        // the dim text of the path bar's buttons, on the bar's own background (the bar's text
        // colour if the dim colour would vanish there)
        let fg = theme::attr(Item::ContentDim) & 0x0F;
        let dim = if fg == bar >> 4 { bar } else { (bar & 0xF0) | fg };
        Looks { bar, content: theme::attr(Item::Content), selected: theme::attr(Item::ContentSelected), dim }
    }
}

/// Where the columns are for a window `cols` wide: (end of the Name column, start of Type,
/// start of Size), the last two `None` when there is no room. The scroll column is the last.
pub fn columns(cols: usize) -> (usize, Option<usize>, Option<usize>) {
    let scroll = cols.saturating_sub(1);
    let size = (cols >= 30).then(|| scroll.saturating_sub(SIZE_W));
    let type_x = (cols >= 44).then(|| scroll.saturating_sub(SIZE_W + TYPE_W + 1));
    let name_end = match (type_x, size) {
        (Some(t), _) => t.saturating_sub(1),
        (None, Some(s)) => s.saturating_sub(1),
        (None, None) => scroll,
    };
    (name_end, type_x, size)
}

/// The scroll thumb in a track of `len` rows: (first row, rows) of `visible` of `total` entries
/// shown from `top`.
pub fn thumb(total: usize, top: usize, visible: usize, len: usize) -> (usize, usize) {
    if total <= visible || len == 0 {
        return (0, len);
    }
    let size = (len * visible / total).clamp(1, len);
    let room = len - size;
    let at = (room * top / (total - visible)).min(room);
    (at, size)
}

pub struct Files {
    pub cwd: String,
    pub entries: Vec<Entry>,
    pub sel: usize,
    pub top: usize,
    pub cols: usize,
    pub rows: usize,
    /// The folders left by Up, Enter or a click, and the name that was chosen there.
    pub back: Vec<(String, String)>,
    pub prompt: Option<Prompt>,
    /// One line on the status row until the next key.
    pub message: String,
    /// Free bytes on the disk, if known.
    pub free: Option<u64>,
    clicks: DoubleClick,
}

impl Files {
    pub fn new() -> Files {
        Files {
            cwd: String::from("/"),
            entries: Vec::new(),
            sel: 0,
            top: 0,
            cols: 80,
            rows: 24,
            back: Vec::new(),
            prompt: None,
            message: String::new(),
            free: None,
            clicks: DoubleClick::new(),
        }
    }

    pub fn set_size(&mut self, cols: usize, rows: usize) {
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self.ensure_visible();
    }

    /// Rows of the list that show.
    pub fn visible(&self) -> usize {
        self.rows.saturating_sub(LIST_TOP + 1)
    }

    /// Shows folder `cwd`'s `entries`; `select` is the name to choose (the first entry if none).
    pub fn set_folder(&mut self, cwd: &str, entries: Vec<Entry>, select: Option<&str>) {
        self.cwd = String::from(cwd);
        self.entries = entries;
        self.sel = select.and_then(|n| self.entries.iter().position(|e| e.name == n)).unwrap_or(0);
        self.top = 0;
        self.prompt = None;
        self.ensure_visible();
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries.get(self.sel)
    }

    pub fn path_of(&self, e: &Entry) -> String {
        kfs::resolve(&self.cwd, &e.name)
    }

    fn parent(&self) -> Option<String> {
        (self.cwd != "/").then(|| kfs::resolve(&self.cwd, ".."))
    }

    fn ensure_visible(&mut self) {
        let vis = self.visible().max(1);
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + vis {
            self.top = self.sel + 1 - vis;
        }
        self.top = self.top.min(self.entries.len().saturating_sub(vis));
    }

    fn select(&mut self, i: usize) {
        self.sel = i.min(self.entries.len().saturating_sub(1));
        self.ensure_visible();
    }

    /// Changes `sel` by `by` rows.
    fn step(&mut self, by: isize) {
        let at = (self.sel as isize + by).clamp(0, self.entries.len().saturating_sub(1) as isize);
        self.select(at as usize);
    }

    fn scroll(&mut self, by: isize) {
        let vis = self.visible().max(1);
        let max = self.entries.len().saturating_sub(vis);
        self.top = (self.top as isize + by).clamp(0, max as isize) as usize;
        // the chosen row stays on the screen
        self.sel = self.sel.clamp(self.top, (self.top + vis - 1).min(self.entries.len().saturating_sub(1)));
    }

    /// The next entry after the chosen one whose name starts with `letter`.
    fn jump(&mut self, letter: u8) -> bool {
        let n = self.entries.len();
        let at = (1..=n).map(|k| (self.sel + k) % n).find(|&i| {
            self.entries[i].name.bytes().next().is_some_and(|b| b.eq_ignore_ascii_case(&letter))
        });
        match at {
            Some(i) => {
                self.select(i);
                true
            }
            None => false,
        }
    }

    /// The act for opening the chosen entry.
    fn open_chosen(&self) -> Act {
        match self.selected() {
            Some(e) if e.is_dir() => Act::Enter(self.path_of(e)),
            Some(e) => Act::Open(self.path_of(e)),
            None => Act::None,
        }
    }

    fn go_up(&self) -> Act {
        self.parent().map_or(Act::None, Act::Enter)
    }

    fn go_back(&mut self) -> Act {
        match self.back.pop() {
            Some((path, name)) => Act::Back(path, name),
            None => Act::None,
        }
    }

    // --- Keys ---

    pub fn handle(&mut self, key: Key) -> Act {
        if key == Key::Close || key == Key::Ctrl(b'q') {
            return Act::Close;
        }
        if self.prompt.is_some() {
            return self.prompt_key(key);
        }
        self.message.clear();
        let vis = self.visible().max(1) as isize;
        match key {
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::Home => self.select(0),
            Key::End => self.select(usize::MAX),
            Key::PageUp => self.step(-(vis - 1).max(1)),
            Key::PageDown => self.step((vis - 1).max(1)),
            Key::Enter => return self.open_chosen(),
            Key::Backspace => return self.go_up(),
            Key::Combo { key: Named::Left, mods } if mods == MOD_ALT => return self.go_back(),
            Key::Combo { key: Named::Menu, .. } => return Act::Menu(None),
            Key::Combo { key: Named::F(10), mods } if mods == MOD_SHIFT => return Act::Menu(None),
            Key::Delete => return self.ask_delete(),
            Key::Char(c) => return self.letter(c),
            _ => {}
        }
        Act::None
    }

    fn letter(&mut self, c: u8) -> Act {
        let chosen = self.selected().cloned();
        let path = chosen.as_ref().map(|e| self.path_of(e));
        match (c.to_ascii_lowercase(), chosen, path) {
            (b'e', Some(e), Some(p)) if !e.is_dir() => Act::Edit(p),
            (b't', Some(e), Some(p)) if !e.is_dir() => Act::EditText(p),
            (b'h', Some(e), Some(p)) if !e.is_dir() => Act::EditHex(p),
            (b'p', e, p) => Act::Paint(e.filter(|e| e.kind == FileType::Image).and(p)),
            (b'w', Some(e), Some(p)) if e.kind == FileType::Image => Act::Wallpaper(p),
            (b'n', Some(e), _) => {
                self.prompt = Some(Prompt::Rename { text: e.name.clone(), from: e.name });
                Act::None
            }
            (b'k', ..) => {
                self.prompt = Some(Prompt::NewFolder { text: String::new() });
                Act::None
            }
            (b'r', ..) => Act::Refresh,
            (b'c', ..) => Act::Menu(None),
            (b'e' | b't' | b'h' | b'w' | b'n', ..) => Act::None,
            (l, ..) if l.is_ascii_graphic() => {
                self.jump(l);
                Act::None
            }
            _ => Act::None,
        }
    }

    fn ask_delete(&mut self) -> Act {
        if let Some(e) = self.selected() {
            let path = self.path_of(e);
            let boot = e.kind.is_system() || path == kfs::BOOT_PATH || path == kfs::KERNEL_PATH;
            self.prompt = Some(Prompt::Delete { name: e.name.clone(), dir: e.is_dir(), boot });
        }
        Act::None
    }

    fn prompt_key(&mut self, key: Key) -> Act {
        let Some(prompt) = self.prompt.take() else { return Act::None };
        match prompt {
            Prompt::Delete { name, dir, boot } => match key {
                Key::Char(b'y' | b'Y') => {
                    Act::Delete(kfs::resolve(&self.cwd, &name))
                }
                Key::Char(b'n' | b'N') | Key::Escape => Act::None,
                _ => {
                    self.prompt = Some(Prompt::Delete { name, dir, boot });
                    Act::None
                }
            },
            Prompt::Rename { from, mut text } => match key {
                Key::Escape => Act::None,
                Key::Enter => {
                    let to = text.trim();
                    if to.is_empty() || to == from {
                        return Act::None;
                    }
                    Act::Rename(kfs::resolve(&self.cwd, &from), kfs::resolve(&self.cwd, to))
                }
                other => {
                    edit_line(&mut text, other);
                    self.prompt = Some(Prompt::Rename { from, text });
                    Act::None
                }
            },
            Prompt::NewFolder { mut text } => match key {
                Key::Escape => Act::None,
                Key::Enter => {
                    let name = text.trim();
                    if name.is_empty() {
                        return Act::None;
                    }
                    Act::Mkdir(kfs::resolve(&self.cwd, name))
                }
                other => {
                    edit_line(&mut text, other);
                    self.prompt = Some(Prompt::NewFolder { text });
                    Act::None
                }
            },
        }
    }

    // --- The mouse ---

    /// What is at text cell (`row`, `col`).
    pub fn hit(&self, row: usize, col: usize) -> Hit {
        if row == 0 {
            return if col < BACK.len() {
                Hit::Back
            } else if (BACK.len() + 1..BACK.len() + 1 + UP.len()).contains(&col) {
                Hit::Up
            } else {
                Hit::Nothing
            };
        }
        if row < LIST_TOP || row >= self.rows.saturating_sub(1) {
            return Hit::Nothing;
        }
        let line = row - LIST_TOP;
        if col + 1 == self.cols {
            let vis = self.visible();
            if line == 0 {
                return Hit::ScrollUp;
            }
            if line + 1 == vis {
                return Hit::ScrollDown;
            }
            let (at, size) = thumb(self.entries.len(), self.top, vis, vis.saturating_sub(2));
            let track = line - 1;
            return if track < at {
                Hit::Track(-1)
            } else if track >= at + size {
                Hit::Track(1)
            } else {
                Hit::Nothing
            };
        }
        let i = self.top + line;
        if line < self.visible() && i < self.entries.len() {
            Hit::Row(i)
        } else {
            Hit::Nothing
        }
    }

    /// A mouse event; `cell` is the cell size in pixels, `now` the tick.
    pub fn mouse(&mut self, event: mouse::Event, cell: (usize, usize), now: u64) -> Act {
        let (row, col) = event.cell(cell);
        match event.action {
            MouseAction::Down(Button::Left) => {
                self.message.clear();
                match self.hit(row, col) {
                    Hit::Back => return self.go_back(),
                    Hit::Up => return self.go_up(),
                    Hit::Row(i) => {
                        self.select(i);
                        if self.clicks.press(i, now) {
                            return self.open_chosen();
                        }
                    }
                    Hit::ScrollUp => self.scroll(-1),
                    Hit::ScrollDown => self.scroll(1),
                    Hit::Track(d) => self.scroll(d as isize * self.visible().saturating_sub(1).max(1) as isize),
                    Hit::Nothing => self.clicks.reset(),
                }
            }
            MouseAction::Down(Button::Right) => {
                if let Hit::Row(i) = self.hit(row, col) {
                    self.select(i);
                    return Act::Menu(Some((row, col)));
                }
            }
            MouseAction::Wheel(n) => self.scroll(n as isize * 3),
            _ => {}
        }
        Act::None
    }

    // --- Drawing ---

    /// The status row: (what it says on the left, what on the right). The left is the question
    /// or message if there is one, else the item count (`4 items`), or `1 of 4: name` when the
    /// chosen name is too long for the Name column.
    pub fn status(&self) -> (String, String) {
        let left = match &self.prompt {
            Some(Prompt::Rename { text, .. }) => format!("Rename to: {text}_"),
            Some(Prompt::NewFolder { text }) => format!("New folder: {text}_"),
            Some(Prompt::Delete { name, boot: true, .. }) => format!("{name} is needed to boot this disk. Delete it anyway? (y/n)"),
            Some(Prompt::Delete { name, dir: true, .. }) => format!("Delete {name} and everything in it? (y/n)"),
            Some(Prompt::Delete { name, .. }) => format!("Delete {name}? (y/n)"),
            None if !self.message.is_empty() => self.message.clone(),
            None => {
                let n = self.entries.len();
                let (name_end, ..) = columns(self.cols);
                match self.selected() {
                    Some(e) if e.name.len() > name_end.saturating_sub(3) => format!("{} of {n}: {}", self.sel + 1, e.name),
                    _ if n == 1 => String::from("1 item"),
                    _ => format!("{n} items"),
                }
            }
        };
        let free = match (self.free, &self.prompt) {
            (Some(f), None) if self.message.is_empty() => format!("Free: {}", size_text(f)),
            _ => String::new(),
        };
        (left, free)
    }

    /// The cells of window row `row` (all `cols` of them).
    pub fn cells(&self, row: usize, looks: &Looks) -> Vec<u16> {
        let cols = self.cols;
        let (name_end, type_x, size_x) = columns(cols);
        let mut cells = vec![vga::cell(b' ', looks.bar); cols];
        let put = |cells: &mut [u16], at: usize, end: usize, text: &str, attr: u8| {
            for (i, b) in text.bytes().enumerate() {
                if at + i < end.min(cells.len()) {
                    cells[at + i] = vga::cell(if (0x20..0x7F).contains(&b) { b } else { b'?' }, attr);
                }
            }
        };
        if row == 0 {
            put(&mut cells, 0, cols, BACK, if self.back.is_empty() { looks.dim } else { looks.bar });
            put(&mut cells, BACK.len() + 1, cols, UP, if self.parent().is_none() { looks.dim } else { looks.bar });
            let room = cols.saturating_sub(PATH_X);
            let path = if self.cwd.len() > room && room > 3 { format!("...{}", &self.cwd[self.cwd.len() - (room - 3)..]) } else { self.cwd.clone() };
            put(&mut cells, PATH_X, cols, &path, looks.bar);
            return cells;
        }
        let last = self.rows.saturating_sub(1);
        if row == 1 {
            put(&mut cells, 3, name_end, "Name", looks.bar);
            if let Some(t) = type_x {
                put(&mut cells, t, t + TYPE_W, "Type", looks.bar);
            }
            if let Some(s) = size_x {
                put(&mut cells, s + SIZE_W - 4, s + SIZE_W, "Size", looks.bar);
            }
            return cells;
        }
        if row == last {
            let (left, right) = self.status();
            let attr = if matches!(self.prompt, Some(Prompt::Delete { .. })) { looks.selected } else { looks.bar };
            put(&mut cells, 1, cols, &left, attr);
            if !right.is_empty() && 1 + left.len() + 2 + right.len() <= cols {
                put(&mut cells, cols - right.len() - 1, cols, &right, looks.bar);
            }
            return cells;
        }
        // a list row
        let line = row - LIST_TOP;
        let i = self.top + line;
        let entry = self.entries.get(i).filter(|_| line < self.visible());
        let attr = if entry.is_some() && i == self.sel { looks.selected } else { looks.content };
        cells.fill(vga::cell(b' ', attr));
        if let Some(e) = entry {
            let width = name_end.saturating_sub(3);
            let name = if e.name.len() > width && width > 3 { format!("{}...", &e.name[..width - 3]) } else { e.name.clone() };
            put(&mut cells, 3, name_end, &name, attr);
            if let Some(t) = type_x {
                put(&mut cells, t, t + TYPE_W, type_label(e.kind), attr);
            }
            if let (Some(s), false) = (size_x, e.is_dir()) {
                let text = size_text(e.size as u64);
                put(&mut cells, s + SIZE_W - text.len().min(SIZE_W), s + SIZE_W, &text, attr);
            }
        }
        // the scroll column
        let vis = self.visible();
        if cols > 1 && vis > 0 {
            let (at, size) = thumb(self.entries.len(), self.top, vis, vis.saturating_sub(2));
            let glyph = if line == 0 {
                ARROW_UP
            } else if line + 1 == vis {
                ARROW_DOWN
            } else if (at..at + size).contains(&(line - 1)) {
                THUMB
            } else {
                TRACK
            };
            cells[cols - 1] = vga::cell(glyph, looks.content);
        }
        cells
    }
}

/// Edits a one-line text with a key: printable characters are added, Backspace removes.
fn edit_line(text: &mut String, key: Key) {
    match key {
        Key::Char(c) if (0x20..0x7F).contains(&c) && c != b'"' => {
            if text.len() < 200 {
                text.push(c as char);
            }
        }
        Key::Backspace => {
            text.pop();
        }
        _ => {}
    }
}

// --- The window's task ---

/// Reads folder `path` into the list. `select`: the name to choose there. On an error the window
/// stays where it was and says why.
pub(super) fn load(files: &mut Files, path: &str, select: Option<&str>) -> bool {
    match fs::with(|fs| fs.read_dir(path)) {
        Ok(infos) => {
            files.set_folder(path, sorted(infos), select);
            files.free = fs::with(|fs| Ok(fs.usage())).ok().map(|(total, used)| (total - used) as u64 * 512);
            true
        }
        Err(e) => {
            files.message = format!("{path}: {e}");
            false
        }
    }
}

/// The Files window's task, showing `folder`.
pub fn run(folder: &str) {
    // Clicks, double-clicks and the wheel come here, relative to the window.
    let _grab = mouse::grab(mouse::Use::Pointer);
    let mut files = Files::new();
    if !load(&mut files, folder, None) {
        // the title says where it is
        let _ = load(&mut files, "/", None);
    }
    let mut shown_folder = String::new();
    let mut generation = u64::MAX;
    let mut screen = Drawn::default();
    let mut pixels = false;
    loop {
        if console::generation() != generation {
            generation = console::generation();
            console::set_cursor_visible(false);
            files.set_size(console::cols(), console::rows());
            pixels = console::has_pixels();
            screen = Drawn::default();
        }
        if files.cwd != shown_folder {
            shown_folder = files.cwd.clone();
            task::rename(task::current(), &launch::files_title(&shown_folder));
        }
        draw(&files, &mut screen, pixels);
        let Some(key) = input::read_key_until(|| console::generation() != generation) else { continue };
        let act = match key {
            Key::Mouse(event) => files.mouse(event, console::cell_px(), pit::ticks()),
            key => files.handle(key),
        };
        if apply(&mut files, act) {
            return;
        }
    }
}

/// Does what `act` asks for. True: close the window.
pub(super) fn apply(files: &mut Files, act: Act) -> bool {
    let cwd = files.cwd.clone();
    let report = |files: &mut Files, r: Result<(), String>| {
        if let Err(e) = r {
            files.message = e;
        }
    };
    match act {
        Act::None => {}
        Act::Close => return true,
        Act::Enter(path) => {
            let before = (files.cwd.clone(), files.selected().map(|e| e.name.clone()).unwrap_or_default());
            if load(files, &path, None) {
                files.back.push(before);
                if files.back.len() > 64 {
                    files.back.remove(0);
                }
            }
        }
        Act::Back(path, name) => {
            // a folder that is gone leaves the window where it was
            let _ = load(files, &path, Some(&name));
        }
        Act::Open(path) => report(files, crate::desktop::open(&path, &[], &cwd, false).map(drop).map_err(cmd_message)),
        Act::Edit(path) => report(files, crate::desktop::open(&path, &[], &cwd, true).map(drop).map_err(cmd_message)),
        Act::EditText(path) => report(files, launch::launch(launch::Launch::TextEditor(Some(path))).map(drop).map_err(cmd_message)),
        Act::EditHex(path) => report(files, launch::edit_as_hex(&path).map(drop).map_err(cmd_message)),
        Act::Paint(file) => report(files, crate::desktop::open_paint(file.as_deref(), &cwd).map(drop).map_err(cmd_message)),
        Act::Wallpaper(path) => match crate::wm::wallpaper::set(&path) {
            Ok(()) => files.message = format!("{} is the wallpaper now", launch::file_name(&path)),
            Err(e) => files.message = e,
        },
        Act::Menu(at) => {
            let (cw, ch) = console::cell_px();
            let (row, col) = at.unwrap_or((LIST_TOP + files.sel.saturating_sub(files.top), 3));
            let bmp = files.selected().is_some_and(|e| e.kind == FileType::Image);
            let dir = files.selected().is_some_and(|e| e.is_dir());
            crate::wm::request(crate::wm::Request::FilesMenu(task::current(), (col * cw) as i32, ((row + 1) * ch) as i32, crate::wm::context::files_flags(bmp, dir, at.is_none())));
        }
        Act::Refresh => {
            let keep = files.selected().map(|e| e.name.clone());
            let _ = load(files, &cwd, keep.as_deref());
        }
        Act::Rename(from, to) => {
            let result = fs::with(|fs| fs.rename(&from, &to));
            match result {
                Ok(()) => {
                    let name = launch::file_name(&to).to_ascii_lowercase();
                    let keep = files.entries.iter().find(|e| e.name.to_ascii_lowercase() == name).map(|e| e.name.clone());
                    let _ = load(files, &cwd, keep.as_deref().or(Some(launch::file_name(&to))));
                }
                Err(e) => files.message = format!("{from}: {e}"),
            }
        }
        Act::Mkdir(path) => match fs::with(|fs| fs.mkdir(&path)) {
            Ok(()) => {
                let _ = load(files, &cwd, Some(launch::file_name(&path)));
            }
            Err(e) => files.message = format!("{path}: {e}"),
        },
        Act::Delete(path) => {
            let dir = fs::with(|fs| fs.stat(&path)).map(|i| i.is_dir).unwrap_or(false);
            match fs::with(|fs| fs.remove(&path, dir)) {
                Ok(()) => {
                    let near = files.sel;
                    let _ = load(files, &cwd, None);
                    files.select(near);
                }
                Err(e) => files.message = format!("{path}: {e}"),
            }
        }
    }
    false
}

fn cmd_message(e: crate::shell::CmdError) -> String {
    match e {
        crate::shell::CmdError::Message(m) => m,
        _ => String::from("could not open it"),
    }
}

/// What is on the window now: the cells of each row, and which row has which icon.
#[derive(Default)]
struct Drawn {
    rows: Vec<Vec<u16>>,
    icons: Vec<Option<FileType>>,
}

/// Draws what changed since the last call: rows of cells (only the changed part of a changed
/// row), then the type icons over them.
fn draw(files: &Files, drawn: &mut Drawn, pixels: bool) {
    let looks = Looks::current();
    let rows = files.rows.min(console::rows());
    let mut changed = false;
    if drawn.rows.len() != rows {
        drawn.rows = vec![Vec::new(); rows];
        drawn.icons = vec![None; rows];
    }
    for row in 0..rows {
        let cells = files.cells(row, &looks);
        // an icon that goes, or changes, needs its two cells drawn again over its pixels, even
        // when the cells themselves did not change
        let icon = (row >= LIST_TOP && row - LIST_TOP < files.visible()).then(|| files.entries.get(files.top + row - LIST_TOP).map(|e| e.kind)).flatten();
        if icon != drawn.icons[row] {
            drawn.icons[row] = icon;
            console::touch_cells(row, 0, 2);
            changed = true;
        }
        let span = crate::paint::changed_span(&drawn.rows[row], &cells);
        if let Some((c0, c1)) = span {
            console::draw_cells_at(row, c0, &cells[c0..c1]);
            drawn.rows[row] = cells;
            changed = true;
        }
    }
    if pixels && changed {
        draw_icons(files, &looks);
    }
}

/// The 16 u type icons over the first two cells of every list row.
fn draw_icons(files: &Files, looks: &Looks) {
    let (cw, ch) = console::cell_px();
    let (w, h) = (2 * cw, ch);
    let scale = crate::display::desk().map_or(100, |d| d.scale);
    let s = gfx::ui::Scale::new(scale);
    let look = theme::current().look();
    let palette = theme::current().palette;
    let rgb = |c: [u8; 3]| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
    let mut buf = vec![0u32; w * h];
    for line in 0..files.visible() {
        let Some(entry) = files.entries.get(files.top + line) else { break };
        let attr = if files.top + line == files.sel { looks.selected } else { looks.content };
        buf.fill(rgb(palette[(attr >> 4) as usize]));
        if let Some(mut canvas) = gfx::Canvas::new(&mut buf, w, h, w) {
            crate::wm::icons::file_art(entry.kind).draw(&mut canvas, &look, s, 0, 0, 1, false);
        }
        for y in 0..h {
            if !console::draw_pixels(0, (LIST_TOP + line) * ch + y, &buf[y * w..(y + 1) * w]) {
                return;
            }
        }
    }
}
