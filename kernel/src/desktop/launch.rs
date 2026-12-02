//! Opening apps in windows of their own, and the Files window.
//!
//! On the windowed desktop, `edit`, `gview` and `paint` typed in a terminal open a window of
//! their own and the prompt comes back at once, as `start` does (`in_window`, `spawn_window`);
//! `view` stays in the terminal. Outside the desktop every command runs where it was typed, as
//! before.
//!
//! `launch` is the one call the desktop's own controls (the Start menu, its Programs, desktop
//! icons) use to open something: each `Launch` names what to open, and it opens in a new task,
//! which on the windowed desktop is a new window that takes the focus.
//!
//! The Files window (M1) is the home screen's icon grid (`Home`) running as a task of its own in
//! a window: folders open in the same window, files open in windows of their own, Ctrl-Q or the
//! close button closes it.

use super::home::{Action, Home, DESKTOP_DIR};
use super::{layout, open, open_paint, open_terminal, request_switch_sized};
use crate::input::{self, Key};
use crate::shell::CmdError;
use crate::{console, fs, mouse, pit, task};
use alloc::format;
use alloc::string::String;

/// What `launch` opens.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Launch {
    /// A terminal, starting in this folder.
    Terminal(String),
    /// A Files window on this folder.
    Files(String),
    /// The text editor on this file (whatever its type), or on an untitled buffer (`None`),
    /// whose first save asks for a name (relative names go in `/desktop`).
    TextEditor(Option<String>),
    /// Paint on this picture, or on a blank canvas (`None`).
    Paint(Option<String>),
    /// A file opened the way `start` opens it: programs and scripts run (in the file's folder)
    /// in a terminal-style window whose output stays until a key, pictures open in the viewer,
    /// other files in an editor, folders in a Files window.
    Open(String),
}

/// Opens `what` in a new task and brings it to the front (on the windowed desktop: a new,
/// focused window). Returns the task's slot. Errors (no such file, no free task, not enough
/// memory) are one line, as a command's are.
pub fn launch(what: Launch) -> Result<usize, CmdError> {
    match what {
        Launch::Terminal(cwd) => open_terminal(&cwd),
        Launch::Files(folder) => open_files(&folder),
        Launch::TextEditor(None) => {
            let editor = crate::editor::Editor::untitled(DESKTOP_DIR);
            spawn_window(crate::editor::UNTITLED, move || editor.run())
        }
        Launch::TextEditor(Some(path)) => {
            let editor = crate::editor::Editor::open(&path).map_err(|e| CmdError::Message(format!("{path}: {e}")))?;
            spawn_window(file_name(&path), move || editor.run())
        }
        Launch::Paint(file) => {
            let cwd = file.as_deref().map_or(String::from(DESKTOP_DIR), folder_of);
            open_paint(file.as_deref(), &cwd)
        }
        Launch::Open(path) => open(&path, &[], &folder_of(&path), false),
    }
}

/// A command typed here opens its app in a window of its own: the windowed desktop runs and
/// this is not its manager (it is a terminal, or a script started on the desktop).
pub fn in_window() -> bool {
    super::is_windowed() && !super::is_manager(task::current())
}

/// Runs `f` as a new task called `name` and brings it to the front (a new window on the
/// windowed desktop).
pub fn spawn_window(name: &str, f: impl FnOnce() + Send + 'static) -> Result<usize, CmdError> {
    spawn_sized(name, None, f)
}

/// `spawn_window` with a window of `grid` cells (columns, rows) instead of the default.
fn spawn_sized(name: &str, grid: Option<(usize, usize)>, f: impl FnOnce() + Send + 'static) -> Result<usize, CmdError> {
    let slot = task::spawn(name, f)?;
    request_switch_sized(slot, grid);
    Ok(slot)
}

/// The Files window's size in cells, as the layouts ask: the home screen's grid is made for
/// 80x24 (the text desktop's screen above its taskbar).
pub const FILES_GRID: (usize, usize) = (80, 24);

/// The last part of a path (the path itself for `/`).
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(path)
}

/// The folder a path is in.
fn folder_of(path: &str) -> String {
    kfs::resolve(path, "..")
}

/// The title of a Files window on `folder`.
pub fn files_title(folder: &str) -> String {
    format!("{folder} - Files")
}

/// Opens a Files window on `folder` (an absolute path, which must be a folder).
pub fn open_files(folder: &str) -> Result<usize, CmdError> {
    let info = fs::with(|fs| fs.stat(folder)).map_err(|e| CmdError::Message(format!("{folder}: {e}")))?;
    if !info.is_dir {
        return Err(CmdError::Message(format!("{folder} is not a folder")));
    }
    let folder = String::from(folder);
    spawn_sized(&files_title(&folder), Some(FILES_GRID), move || files(&folder))
}

/// The Files window's task: the icon grid of `folder` on this task's screen, with its keys and
/// mouse as on the home screen.
fn files(folder: &str) {
    // Clicks, double-clicks and drags on the grid come here, relative to the window.
    let _grab = mouse::grab(mouse::Use::Pointer);
    let mut home = Home::new();
    home.files = true;
    home.load(folder);
    let mut shown_folder = String::new();
    let mut generation = u64::MAX;
    loop {
        if console::generation() != generation {
            generation = console::generation();
            console::set_cursor_visible(false);
            home.set_screen(console::cols(), console::rows());
        }
        if home.cwd != shown_folder {
            shown_folder = home.cwd.clone();
            task::rename(task::current(), &files_title(&shown_folder));
        }
        if home.dirty {
            home.render();
        }
        let Some(key) = input::read_key_until(|| console::generation() != generation) else { continue };
        let action = match key {
            // The window is being closed.
            Key::Close => return,
            Key::Mouse(event) => home.mouse(event, console::cell_px(), pit::ticks()),
            key => home.handle(key),
        };
        if files_action(&mut home, action) {
            return;
        }
    }
}

/// Does what the grid asked for. True: close the window (Ctrl-Q).
pub(super) fn files_action(home: &mut Home, action: Action) -> bool {
    let cwd = home.cwd.clone();
    let result = match action {
        Action::None => Ok(()),
        Action::Quit | Action::QuitNow => return true,
        Action::Enter(path) => {
            home.load(&path);
            Ok(())
        }
        Action::Open(path) => open(&path, &[], &cwd, false).map(drop),
        Action::Edit(path) => open(&path, &[], &cwd, true).map(drop),
        Action::NewTerminal => open_terminal(&cwd).map(drop),
        Action::Paint(file) => open_paint(file.as_deref(), &cwd).map(drop),
        Action::SaveLayout(places) => layout::save(&cwd, &places)
            .map_err(|e| CmdError::Message(format!("could not save the icon places: {e}"))),
    };
    if let Err(CmdError::Message(message)) = result {
        home.message = message;
        home.dirty = true;
    }
    false
}
