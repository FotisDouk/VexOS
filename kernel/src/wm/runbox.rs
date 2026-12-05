//! The Run box (Alt+R, Win+R): one text line. Enter runs it as `start` runs a name (a trailing
//! `&` starts it as a background job instead), Up and Down browse the last 16 lines, Esc closes,
//! and a message below shows what went wrong (`no such program: x`). This is the pure part: the
//! line, its history and its keys. `ui.rs` draws it and `resolve` here finds what the line names.

use crate::input::Key;
use alloc::string::String;
use alloc::vec::Vec;

/// How many lines the history keeps.
pub const HISTORY: usize = 16;
/// The longest line.
pub const LINE_MAX: usize = 200;

/// What has the keyboard in the box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Field,
    Ok,
    Cancel,
}

/// What a key asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Act {
    None,
    /// Run this line.
    Run(String),
    Close,
}

pub struct RunBox {
    pub text: String,
    /// The last lines run, the oldest first.
    pub history: Vec<String>,
    /// While browsing with Up and Down: which history line shows. The line typed before is kept
    /// in `draft`.
    at: Option<usize>,
    draft: String,
    pub message: String,
    pub focus: Focus,
}

/// Puts `line` at the end of `history`: a line equal to the last one is not added again, an
/// older equal one moves to the end, and only the last `HISTORY` stay.
pub fn remember(history: &mut Vec<String>, line: &str) {
    history.retain(|l| l != line);
    history.push(String::from(line));
    while history.len() > HISTORY {
        history.remove(0);
    }
}

impl RunBox {
    pub fn new(history: Vec<String>) -> RunBox {
        RunBox { text: String::new(), history, at: None, draft: String::new(), message: String::new(), focus: Focus::Field }
    }

    pub fn key(&mut self, key: Key) -> Act {
        match key {
            Key::Escape | Key::Close => return Act::Close,
            Key::Enter => match self.focus {
                Focus::Cancel => return Act::Close,
                _ => {
                    let line = self.text.trim();
                    if line.is_empty() {
                        return Act::None;
                    }
                    return Act::Run(String::from(line));
                }
            },
            Key::Char(b'\t') | Key::Combo { key: crate::input::Named::Tab, .. } => {
                self.focus = match self.focus {
                    Focus::Field => Focus::Ok,
                    Focus::Ok => Focus::Cancel,
                    Focus::Cancel => Focus::Field,
                };
            }
            Key::Up if self.focus == Focus::Field => self.browse(true),
            Key::Down if self.focus == Focus::Field => self.browse(false),
            Key::Left | Key::Right | Key::Up | Key::Down if self.focus != Focus::Field => {
                self.focus = match (self.focus, matches!(key, Key::Left | Key::Up)) {
                    (Focus::Ok, true) => Focus::Field,
                    (Focus::Cancel, true) => Focus::Ok,
                    (Focus::Field, _) | (Focus::Ok, false) => Focus::Cancel,
                    (Focus::Cancel, false) => Focus::Cancel,
                };
            }
            Key::Char(c) if (0x20..0x7F).contains(&c) => {
                self.focus = Focus::Field;
                if self.text.len() < LINE_MAX {
                    self.text.push(c as char);
                }
                self.typed();
            }
            Key::Backspace => {
                self.focus = Focus::Field;
                self.text.pop();
                self.typed();
            }
            Key::Ctrl(b'u') => {
                self.text.clear();
                self.typed();
            }
            _ => {}
        }
        Act::None
    }

    /// The text was edited: it is the draft, not a history line, and the message is old news.
    fn typed(&mut self) {
        self.at = None;
        self.message.clear();
    }

    /// Up (`older`) or Down: the history line before or after the one shown; Down past the
    /// newest brings back the line that was being typed.
    fn browse(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() - 1;
        let next = match (self.at, older) {
            (None, true) => {
                self.draft = core::mem::take(&mut self.text);
                Some(last)
            }
            (None, false) => return,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i < last => Some(i + 1),
            (Some(_), false) => None,
        };
        self.at = next;
        self.text = match next {
            Some(i) => self.history[i].clone(),
            None => core::mem::take(&mut self.draft),
        };
        self.message.clear();
    }
}

/// What a Run line asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Line {
    /// Open this file (an absolute path) with these arguments, as `start` does.
    Open(String, Vec<String>),
    /// Start these words (a program or script and its arguments) as a background job: the line
    /// ended in `&` (`Shell::start_job` finds the program).
    Job(Vec<String>),
}

/// Finds what a Run line names, as `start` does: a path, or a program, script or file by name in
/// `/desktop` and then `/programs`, with the arguments after it; or, with a trailing `&`, a
/// background job.
pub fn resolve(line: &str) -> Result<Line, String> {
    let (tokens, background) = crate::shell::split_background(line).map_err(|e| match e {
        crate::shell::CmdError::Message(m) if m.contains("quote") => String::from("the quotes do not match"),
        crate::shell::CmdError::Message(m) => m,
        crate::shell::CmdError::Usage => String::from("nothing to run"),
    })?;
    let Some((name, args)) = tokens.split_first() else { return Err(String::from("nothing to run")) };
    if background {
        return Ok(Line::Job(tokens));
    }
    let shell = crate::shell::Shell::with_cwd(crate::desktop::home::DESKTOP_DIR);
    let mut path = shell.path(name);
    if crate::fs::with(|fs| fs.stat(&path)).is_err() {
        path = shell.find_runnable(name).ok_or_else(|| alloc::format!("no such program: {name}"))?;
    }
    Ok(Line::Open(path, args.to_vec()))
}
