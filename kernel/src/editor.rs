//! Full-screen text editor (`edit <file>`), drawn on the screen and mirrored to a serial
//! terminal. All rows but the last show the text, the last is the status bar. The colors come
//! from the theme (`editor`, `editor.status`, `editor.dim`).
//!
//! Keys: arrows, Home/End, PgUp/PgDn, Backspace/Delete, Enter, Tab (4 spaces).
//! Ctrl-S or Ctrl-O saves; Ctrl-Q or Ctrl-X quits (twice if there are unsaved changes).
//!
//! An untitled buffer (`Editor::untitled`, the desktop's Text Editor) has no file yet: its first
//! save asks `Save as:` on the status row, and a name that exists asks `replace? (y/n)` first.

use crate::console::{self, Style};
use crate::input::{self, Key};
use crate::theme::{self, Item};
use crate::{fs, task};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const TAB: usize = 4;
/// What the status bar (and the window title) calls a buffer that has no file yet.
pub const UNTITLED: &str = "Untitled";
/// The longest name the `Save as:` prompt takes.
const MAX_NAME: usize = 255;

pub struct Editor {
    /// The file; `None` for an untitled buffer, whose first save asks for a name.
    path: Option<String>,
    /// The folder that names typed at `Save as:` are relative to.
    folder: String,
    /// The `Save as:` prompt while it is open: the name typed so far.
    save_as: Option<String>,
    /// Asking `replace? (y/n)` before saving over this existing file: its full path and the name
    /// as typed (No goes back to the prompt with it).
    replace: Option<(String, String)>,
    lines: Vec<Vec<u8>>,
    /// Cursor position in the text.
    line: usize,
    col: usize,
    /// First visible line and column.
    top: usize,
    left: usize,
    modified: bool,
    quit_armed: bool,
    message: String,
    /// The screen's size: rows of text (the status bar is below them) and columns.
    text_rows: usize,
    width: usize,
    /// `console::generation` when the screen was last drawn in full.
    generation: u64,
    /// What each screen row currently shows, so only changed rows are redrawn.
    shown: Vec<Option<(Vec<u8>, Style)>>,
}

impl Editor {
    /// Opens `path`, or starts an empty buffer if the file does not exist yet.
    pub fn open(path: &str) -> fs::Result<Editor> {
        let (lines, message) = match fs::with(|fs| fs.read(path)) {
            Ok(data) if !survives_text_editing(&data) => (
                split_lines(&data),
                String::from("Note: tabs, CR, binary bytes change on save (edit -x: hex)"),
            ),
            Ok(data) => (split_lines(&data), alloc::format!("{} bytes", data.len())),
            Err(fs::FsError::Fs(kfs::Error::NotFound)) => (vec![Vec::new()], String::from("new file")),
            Err(e) => return Err(e),
        };
        Ok(Editor::with_lines(Some(String::from(path)), kfs::resolve(path, ".."), lines, message))
    }

    /// An empty buffer with no file: the first save asks for a name, relative to `folder`.
    pub fn untitled(folder: &str) -> Editor {
        Editor::with_lines(None, String::from(folder), vec![Vec::new()], String::new())
    }

    fn with_lines(path: Option<String>, folder: String, lines: Vec<Vec<u8>>, message: String) -> Editor {
        Editor {
            path,
            folder,
            save_as: None,
            replace: None,
            lines,
            line: 0,
            col: 0,
            top: 0,
            left: 0,
            modified: false,
            quit_armed: false,
            message,
            text_rows: console::rows().saturating_sub(1).max(1),
            width: console::cols(),
            generation: u64::MAX,
            shown: Vec::new(),
        }
    }

    /// The file being edited (`None`: untitled).
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// The `Save as:` prompt is open: the name typed so far.
    pub fn save_as_prompt(&self) -> Option<&str> {
        self.save_as.as_deref()
    }

    /// Asking whether to replace this file (full path).
    pub fn replace_question(&self) -> Option<&str> {
        self.replace.as_ref().map(|(path, _)| path.as_str())
    }

    /// The message the status bar shows next (empty: the key reminder).
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Puts the cursor at the start of line `number` (1-based; past the end = the last line).
    pub fn go_to_line(mut self, number: usize) -> Editor {
        self.line = number.saturating_sub(1).min(self.lines.len() - 1);
        self
    }

    /// Runs until the user quits. Clears the screen afterwards.
    pub fn run(mut self) {
        // In a window, its close button quits as Ctrl-Q does, and leaving the desktop names it
        // while it has unsaved changes.
        let quit = crate::wm::quit_by_key();
        let saved = console::attr();
        console::set_attr(theme::attr(Item::Editor));
        console::clear();
        loop {
            self.render();
            quit.set_unsaved(self.modified);
            // A new display mode or theme: draw everything again at once.
            let Some(key) = input::read_key_until(|| console::generation() != self.generation) else { continue };
            if !self.handle(key) {
                break;
            }
        }
        console::set_attr(saved);
        console::clear();
    }

    /// Applies one key. Returns false to quit.
    pub fn handle(&mut self, key: Key) -> bool {
        // The status-row questions take the keys first. Quitting (Ctrl-Q, Ctrl-X, the window's
        // close) ends the question and goes on as usual.
        let quitting = matches!(key, Key::Close | Key::Ctrl(b'q' | b'x'));
        if self.replace.is_some() || self.save_as.is_some() {
            if !quitting {
                self.handle_question(key);
                return true;
            }
            self.replace = None;
            self.save_as = None;
        }
        let quit_armed = core::mem::take(&mut self.quit_armed);
        match key {
            // The task is being closed: quit, without saving.
            Key::Close => return false,
            Key::Ctrl(b's' | b'o') => match self.path.clone() {
                Some(path) => self.save_to(&path),
                None => self.save_as = Some(String::new()),
            },
            Key::Ctrl(b'q' | b'x') => {
                if !self.modified || quit_armed {
                    return false;
                }
                self.quit_armed = true;
                self.message = String::from("Unsaved changes! Press Ctrl-Q again to quit without saving.");
            }
            Key::Char(b'\t') => {
                let spaces = TAB - self.col % TAB;
                for _ in 0..spaces {
                    self.insert(b' ');
                }
            }
            Key::Char(c) => self.insert(c),
            Key::Enter => {
                let rest = self.lines[self.line].split_off(self.col);
                self.lines.insert(self.line + 1, rest);
                self.line += 1;
                self.col = 0;
                self.modified = true;
            }
            Key::Backspace => {
                if self.col > 0 {
                    self.col -= 1;
                    self.lines[self.line].remove(self.col);
                    self.modified = true;
                } else if self.line > 0 {
                    let current = self.lines.remove(self.line);
                    self.line -= 1;
                    self.col = self.lines[self.line].len();
                    self.lines[self.line].extend(current);
                    self.modified = true;
                }
            }
            Key::Delete => {
                if self.col < self.lines[self.line].len() {
                    self.lines[self.line].remove(self.col);
                    self.modified = true;
                } else if self.line + 1 < self.lines.len() {
                    let next = self.lines.remove(self.line + 1);
                    self.lines[self.line].extend(next);
                    self.modified = true;
                }
            }
            Key::Left => {
                if self.col > 0 {
                    self.col -= 1;
                } else if self.line > 0 {
                    self.line -= 1;
                    self.col = self.lines[self.line].len();
                }
            }
            Key::Right => {
                if self.col < self.lines[self.line].len() {
                    self.col += 1;
                } else if self.line + 1 < self.lines.len() {
                    self.line += 1;
                    self.col = 0;
                }
            }
            Key::Up => self.move_lines(-1),
            Key::Down => self.move_lines(1),
            Key::PageUp => self.move_lines(-(self.text_rows.max(2) as isize - 1)),
            Key::PageDown => self.move_lines(self.text_rows.max(2) as isize - 1),
            Key::Home => self.col = 0,
            Key::End => self.col = self.lines[self.line].len(),
            _ => {}
        }
        true
    }

    fn insert(&mut self, c: u8) {
        self.lines[self.line].insert(self.col, c);
        self.col += 1;
        self.modified = true;
    }

    fn move_lines(&mut self, delta: isize) {
        let target = (self.line as isize + delta).clamp(0, self.lines.len() as isize - 1);
        self.line = target as usize;
        self.col = self.col.min(self.lines[self.line].len());
    }

    pub fn text(&self) -> Vec<u8> {
        let mut data = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            data.extend_from_slice(line);
            if i + 1 < self.lines.len() || !line.is_empty() {
                data.push(b'\n');
            }
        }
        data
    }

    /// A key while `Save as:` or `replace? (y/n)` is asked.
    fn handle_question(&mut self, key: Key) {
        if let Some((path, typed)) = self.replace.take() {
            match key {
                Key::Char(b'y' | b'Y') => self.save_to(&path),
                // No: back to the prompt, to change the name.
                Key::Char(b'n' | b'N') | Key::Escape => self.save_as = Some(typed),
                _ => self.replace = Some((path, typed)),
            }
            return;
        }
        let Some(text) = self.save_as.as_mut() else { return };
        match key {
            Key::Char(c) if (0x20..0x7F).contains(&c) && text.len() < MAX_NAME => text.push(c as char),
            Key::Backspace => {
                text.pop();
            }
            Key::Enter => {
                let typed = self.save_as.take().unwrap_or_default();
                self.save_as_name(typed);
            }
            Key::Escape => {
                self.save_as = None;
                self.message = String::from("Not saved");
            }
            _ => {}
        }
    }

    /// Enter at `Save as:`: saves under the name typed (relative names are in `folder`), after
    /// asking if that file exists.
    fn save_as_name(&mut self, typed: String) {
        let name = typed.trim();
        if name.is_empty() {
            self.message = String::from("Not saved: no name given");
            return;
        }
        let path = kfs::resolve(&self.folder, name);
        match fs::with(|fs| fs.stat(&path)) {
            Ok(info) if info.is_dir => self.message = alloc::format!("Not saved: {path} is a folder"),
            Ok(_) => self.replace = Some((path, typed)),
            Err(fs::FsError::Fs(kfs::Error::NotFound)) => self.save_to(&path),
            Err(e) => self.message = alloc::format!("Not saved: {path}: {e}"),
        }
    }

    /// Writes the text to `path`, which becomes the editor's file.
    fn save_to(&mut self, path: &str) {
        let data = self.text();
        self.message = match fs::with(|fs| fs.write(path, &data)) {
            Ok(()) => {
                self.modified = false;
                if self.path.as_deref() != Some(path) {
                    self.path = Some(String::from(path));
                    self.folder = kfs::resolve(path, "..");
                    // A desktop task is named after its file (the window's title, the
                    // taskbar); the boot shell keeps its name.
                    if task::current() != task::BOOT {
                        task::rename(task::current(), crate::desktop::launch::file_name(path));
                    }
                }
                alloc::format!("Saved {} bytes", data.len())
            }
            Err(e) => alloc::format!("Save failed: {e}"),
        };
    }

    fn scroll_into_view(&mut self) {
        if self.line < self.top {
            self.top = self.line;
        } else if self.line >= self.top + self.text_rows {
            self.top = self.line + 1 - self.text_rows;
        }
        if self.col < self.left {
            self.left = self.col;
        } else if self.col >= self.left + self.width {
            self.left = self.col + 1 - self.width;
        }
    }

    fn draw(&mut self, row: usize, text: Vec<u8>, style: Style) {
        let wanted = Some((text, style));
        if self.shown[row] != wanted {
            let (text, style) = wanted.as_ref().unwrap();
            console::draw_row(row, text, *style);
            self.shown[row] = wanted;
        }
    }

    /// After a change of display mode or theme: takes the screen's new size, and forgets what
    /// the rows show so all of them are drawn.
    fn refit(&mut self) {
        let generation = console::generation();
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        self.text_rows = console::rows().saturating_sub(1).max(1);
        self.width = console::cols();
        self.shown = vec![None; self.text_rows + 1];
        console::set_attr(theme::attr(Item::Editor));
    }

    fn render(&mut self) {
        self.refit();
        self.scroll_into_view();
        let width = self.width;
        for row in 0..self.text_rows {
            let (text, style) = match self.lines.get(self.top + row) {
                Some(line) => {
                    let visible = line.get(self.left..).unwrap_or(&[]);
                    (visible[..visible.len().min(width)].to_vec(), Style::Normal)
                }
                None => (b"~".to_vec(), Style::Dim),
            };
            self.draw(row, text, style);
        }
        if let Some(status) = self.question(width) {
            // The cursor waits after the question, at the end of the row at most.
            let col = status.len().min(width.saturating_sub(1));
            self.draw(self.text_rows, status.into_bytes(), Style::Inverse);
            console::place_cursor(self.text_rows, col);
            return;
        }
        if self.quit_armed && !self.message.is_empty() {
            // The quit warning takes the whole row, so none of it is cut off by the position.
            let mut status = alloc::format!(" {}", self.message);
            status.truncate(width);
            self.draw(self.text_rows, status.into_bytes(), Style::Inverse);
            self.message.clear();
            console::place_cursor(self.line - self.top, self.col - self.left);
            return;
        }
        let file = self.path.as_deref().unwrap_or(UNTITLED);
        let name = alloc::format!(" {}{}", file, if self.modified { " [modified]" } else { "" });
        let position = alloc::format!("Ln {}, Col {} ", self.line + 1, self.col + 1);
        let hint = if self.message.is_empty() { "^S save  ^Q quit" } else { self.message.as_str() };
        let mut status = alloc::format!("{name}  |  {hint}");
        let pad = width.saturating_sub(status.len() + position.len());
        status.extend(core::iter::repeat_n(' ', pad));
        status.push_str(&position);
        status.truncate(width);
        self.draw(self.text_rows, status.into_bytes(), Style::Inverse);
        self.message.clear();
        console::place_cursor(self.line - self.top, self.col - self.left);
    }

    /// The status row while a question is asked: ` Save as: name` (the end of a name too long
    /// for the row), or ` NAME exists: replace? (y/n)`. Pure.
    pub fn question(&self, width: usize) -> Option<String> {
        if let Some((path, _)) = &self.replace {
            let mut text = alloc::format!(" {path} exists: replace? (y/n) ");
            text.truncate(width);
            return Some(text);
        }
        let typed = self.save_as.as_ref()?;
        let label = " Save as: ";
        let room = width.saturating_sub(label.len() + 1);
        let shown = &typed[typed.len().saturating_sub(room)..];
        Some(alloc::format!("{label}{shown}"))
    }
}

/// False if saving the text unchanged would still change the file: the editor expands tabs,
/// drops `\r`, and shows other control or non-ASCII bytes as they are on screen.
fn survives_text_editing(data: &[u8]) -> bool {
    data.iter().all(|&b| b == b'\n' || (0x20..0x7F).contains(&b))
}

/// Splits file contents into lines, dropping `\r` and expanding tabs.
fn split_lines(data: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = vec![Vec::new()];
    for &b in data {
        match b {
            b'\n' => lines.push(Vec::new()),
            b'\r' => {}
            b'\t' => {
                let line = lines.last_mut().unwrap();
                let spaces = TAB - line.len() % TAB;
                line.extend(core::iter::repeat_n(b' ', spaces));
            }
            _ => lines.last_mut().unwrap().push(b),
        }
    }
    if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}
