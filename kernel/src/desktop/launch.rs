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
//! The Files window (`files.rs`) is a list of one folder in a cell window of its own: folders
//! open in the same window, files open in windows of their own, Ctrl-Q or the close button closes
//! it.

use super::home::DESKTOP_DIR;
use super::{open, open_paint, open_terminal, request_switch_sized};
use crate::shell::CmdError;
use crate::{fs, task};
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
    /// The Task Manager (one only: a second request shows the first).
    TaskManager,
    /// The 3D Demo on a scene (as many windows as you like).
    Demo3d(crate::demo3d::Scene),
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
        Launch::TaskManager => open_task_manager(),
        Launch::Demo3d(scene) => open_demo3d(scene),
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
pub fn spawn_sized(name: &str, grid: Option<(usize, usize)>, f: impl FnOnce() + Send + 'static) -> Result<usize, CmdError> {
    let slot = task::spawn(name, f)?;
    request_switch_sized(slot, grid);
    Ok(slot)
}

/// The Files window's size in cells, as the layouts ask: the home screen's grid is made for
/// 80x24 (the text desktop's screen above its taskbar).
pub const FILES_GRID: (usize, usize) = (80, 24);
/// The Image Viewer's client in cells: 632 x 448 u, a window of 640 x 480 u.
pub const VIEWER_GRID: (usize, usize) = (79, 28);
/// Paint's client in cells: 696 x 448 u (canvas 583 x 432, panel 112), a window of 704 x 480 u.
pub const PAINT_GRID: (usize, usize) = (87, 28);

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
    spawn_sized(&files_title(&folder), Some(FILES_GRID), move || super::files::run(&folder))
}

/// Opens `path` in the hex editor, in a window of its own (any file can be edited as hex).
pub fn edit_as_hex(path: &str) -> Result<usize, CmdError> {
    let editor = crate::hexedit::HexEditor::open(path).map_err(|e| CmdError::Message(format!("{path}: {e}")))?;
    spawn_window(file_name(path), move || editor.run())
}

/// Opens the Task Manager (`taskmgr.rs`), or shows the one that is open. Only on the windowed
/// desktop.
pub fn open_task_manager() -> Result<usize, CmdError> {
    if !super::is_windowed() {
        return Err(CmdError::Message(String::from("the Task Manager needs the windowed desktop (use 'tasks' and 'jobs' here)")));
    }
    if let Some(t) = task::list().into_iter().find(|t| t.kind == task::Kind::Window && t.name == super::taskmgr::TITLE) {
        crate::wm::request(crate::wm::Request::Show(t.slot, None));
        return Ok(t.slot);
    }
    spawn_sized(super::taskmgr::TITLE, Some(super::taskmgr::GRID), super::taskmgr::run)
}

/// Opens a model viewer window on the `.obj` file at `path` (absolute), `wire`: as a wireframe.
/// The file is read first, so a bad one is refused with one line and no window opens.
pub fn open_model(path: &str, wire: bool) -> Result<usize, CmdError> {
    if !super::is_windowed() {
        return Err(CmdError::Message(String::from("model: needs the desktop")));
    }
    let name = file_name(path);
    let viewer = crate::modelview::Viewer::open(path, wire).map_err(|e| CmdError::Message(format!("model: {name}: {e}")))?;
    spawn_sized(name, Some(crate::modelview::GRID), move || crate::modelview::run(viewer))
}

/// Opens a 3D Demo window on `scene` (`demo3d.rs`). Only on the windowed desktop.
pub fn open_demo3d(scene: crate::demo3d::Scene) -> Result<usize, CmdError> {
    if !super::is_windowed() {
        return Err(CmdError::Message(String::from("3d: needs the desktop")));
    }
    spawn_sized(crate::demo3d::TITLE, Some(crate::demo3d::GRID), move || crate::demo3d::run(scene))
}
