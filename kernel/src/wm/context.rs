//! Context menus (M2): what each one lists, as data, so the entries, their keys and what they do
//! can be tested without a screen. `ui.rs` draws them with `gfx::ui::menu` (the window menu's
//! widget), follows the pointer and keys in them, and carries out the entry picked.
//!
//! Four menus: "Move to desktop" (M3), a desktop icon (Open, Edit, Set as wallpaper for a picture), the wallpaper (Arrange
//! icons, Refresh, New Terminal, Paint) and an entry of a Files window (Open, Edit as text, Edit
//! as hex, Set as wallpaper for a picture, Rename, Delete). A taskbar button's right click opens
//! the window menu (Restore, Move, Size, Minimise, Maximise, Close), which has what a taskbar menu
//! needs. A Files window's menu does nothing itself: the entry picked is the key the window has
//! for it (`Act::Send`).

use crate::input::Key;
use alloc::vec;
use alloc::vec::Vec;
use gfx::ui::menu::Entry;

/// Which menu, and what decides its entries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A desktop icon. `edit`: it is a file that can be edited; `bmp`: it is a picture.
    Icon { edit: bool, bmp: bool },
    Wallpaper,
    /// An entry of a Files window. `dir`: a folder (it cannot be edited); `bmp`: a picture.
    Files { dir: bool, bmp: bool },
    /// "Move to desktop": `Desktop 1` to `Desktop n` (the one the window is on, `from`, is off),
    /// then `New desktop` while there are fewer than eight.
    MoveTo { n: usize, from: usize },
}

/// What an entry does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    IconOpen,
    IconEdit,
    IconWallpaper,
    Arrange,
    Refresh,
    NewTerminal,
    NewPaint,
    /// A Files window's entry: the key it has for it.
    Send(Key),
    /// Move the window to desktop `i` (from 0), or to a new one.
    MoveTo(usize),
    MoveToNew,
}

/// One row of a menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Item { label: &'static str, key: u8, hint: &'static str, disabled: bool, act: Act },
    Separator,
}

const fn item(label: &'static str, key: u8, hint: &'static str, disabled: bool, act: Act) -> Row {
    Row::Item { label, key, hint, disabled, act }
}

/// The rows of a menu.
pub fn rows(kind: Kind) -> Vec<Row> {
    match kind {
        Kind::Icon { edit, bmp } => {
            let mut rows = vec![item("Open", b'o', "Enter", false, Act::IconOpen), item("Edit", b'e', "E", !edit, Act::IconEdit)];
            if bmp {
                rows.push(item("Set as wallpaper", b'w', "", false, Act::IconWallpaper));
            }
            rows
        }
        Kind::Wallpaper => vec![
            item("Arrange icons", b'a', "A", false, Act::Arrange),
            item("Refresh", b'r', "R", false, Act::Refresh),
            Row::Separator,
            item("New Terminal", b't', "T", false, Act::NewTerminal),
            item("Paint", b'p', "P", false, Act::NewPaint),
        ],
        Kind::MoveTo { n, from } => {
            const NAMES: [&str; super::MAX_DESKTOPS] = ["Desktop 1", "Desktop 2", "Desktop 3", "Desktop 4", "Desktop 5", "Desktop 6", "Desktop 7", "Desktop 8"];
            let mut rows: Vec<Row> = (0..n.min(NAMES.len())).map(|i| item(NAMES[i], b'1' + i as u8, "", i == from, Act::MoveTo(i))).collect();
            if n < super::MAX_DESKTOPS {
                rows.push(Row::Separator);
                rows.push(item("New desktop", b'n', "", false, Act::MoveToNew));
            }
            rows
        }
        Kind::Files { dir, bmp } => {
            let mut rows = vec![
                item("Open", b'o', "Enter", false, Act::Send(Key::Enter)),
                item("Edit as text", b't', "T", dir, Act::Send(Key::Char(b't'))),
                item("Edit as hex", b'h', "H", dir, Act::Send(Key::Char(b'h'))),
            ];
            if bmp {
                rows.push(item("Set as wallpaper", b'w', "W", false, Act::Send(Key::Char(b'w'))));
            }
            rows.push(Row::Separator);
            rows.push(item("Rename", b'n', "N", false, Act::Send(Key::Char(b'n'))));
            rows.push(item("Delete", b'd', "Del", false, Act::Send(Key::Delete)));
            rows
        }
    }
}

/// The rows as the menu widget draws them.
pub fn entries(rows: &[Row]) -> Vec<Entry<'static>> {
    rows.iter()
        .map(|r| match *r {
            Row::Item { label, key, hint, disabled, .. } => Entry::Item { label: label.as_bytes(), key, hint: hint.as_bytes(), disabled },
            Row::Separator => Entry::Separator,
        })
        .collect()
}

/// What picking row `i` does (`None`: a separator, a disabled row, or no such row).
pub fn pick(rows: &[Row], i: usize) -> Option<Act> {
    match rows.get(i)? {
        Row::Item { disabled: false, act, .. } => Some(*act),
        _ => None,
    }
}

/// A Files window's menu as one byte, for `wm::Request::FilesMenu`: bit 0 a picture, bit 1 a
/// folder, bit 2 opened by a key (the first row is focused).
pub fn files_flags(bmp: bool, dir: bool, keys: bool) -> u8 {
    bmp as u8 | (dir as u8) << 1 | (keys as u8) << 2
}

/// The menu a Files window asked for (`files_flags`), and whether a key opened it.
pub fn files_kind(flags: u8) -> (Kind, bool) {
    (Kind::Files { bmp: flags & 1 != 0, dir: flags & 2 != 0 }, flags & 4 != 0)
}
