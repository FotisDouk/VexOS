//! The Task Manager window (M4): every task in a table on the window's cell grid, with a summary
//! line above and the keys below.
//!
//! ```text
//!  RAM 41 of 512 MiB free   up 0:02:14   7 tasks (2 background)     <- row 0: summary
//!   ID  Name          Kind        State        Desk  CPU  Memory  Run time   <- row 1: header
//!    1  Terminal      window      running      1      0%       -   0:00:12
//!    2  clock         background  waiting      -      1%   1 MiB   0:02:14
//!  Enter show  Del end task  F force end  R refresh                   <- last row: hints, or a question
//! ```
//!
//! `Manager::handle` and `Manager::mouse` turn keys and mouse events into `Act`s without touching
//! the tasks or the screen, so the self-tests drive them; `Manager::cells` makes a row of cells
//! from the state; `run` is the window's task: it samples the tasks about once a second (`sample`),
//! does what an `Act` asks for and draws.

use super::files::{thumb, Looks};
use crate::input::{self, Key};
use crate::mouse::{self, Action as MouseAction, Button, DoubleClick};
use crate::{console, paging, pit, task, vga};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The window's title and its size in cells (a window of 648 x 352 u).
pub const TITLE: &str = "Task Manager";
pub const GRID: (usize, usize) = (80, 20);
/// How often the table is made again (ticks): once a second.
const REFRESH_TICKS: u64 = 100;
/// Code page 437 scroll column glyphs (design 5.1).
const ARROW_UP: u8 = 0x1E;
const ARROW_DOWN: u8 = 0x1F;
const TRACK: u8 = 0xB0;
const THUMB: u8 = 0xDB;
/// The list starts at this row.
const LIST_TOP: usize = 2;
/// The Name column starts here (ID is in 1..5), and is at least this wide before columns go.
const NAME_X: usize = 6;
const NAME_MIN: usize = 12;

/// One task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Row {
    pub id: u32,
    pub slot: usize,
    pub name: String,
    pub background: bool,
    pub state: String,
    pub desk: Option<usize>,
    /// The share of the timer ticks it ran in the last second, in percent.
    pub cpu: u32,
    /// The memory its program uses (`1 MiB`) for a task that runs one, else `-`.
    pub memory: String,
    pub ticks: u64,
    /// Cannot be ended here: the boot task (the desktop's own) and this window.
    pub protected: bool,
}

/// The numbers of the summary line.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Summary {
    pub free_mib: usize,
    pub total_mib: usize,
    pub uptime_secs: u64,
    pub tasks: usize,
    pub background: usize,
}

/// The summary line: `RAM 41 of 512 MiB free   up 0:02:14   7 tasks (2 background)`.
pub fn summary_line(s: &Summary) -> String {
    let tasks = if s.tasks == 1 { String::from("1 task") } else { format!("{} tasks", s.tasks) };
    format!("RAM {} of {} MiB free   up {}   {tasks} ({} background)", s.free_mib, s.total_mib, clock(s.uptime_secs), s.background)
}

/// Seconds as `h:mm:ss`.
pub fn clock(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// A question the window asks in its last row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Prompt {
    pub id: u32,
    pub force: bool,
}

/// What a key or click asks the window's task to do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Act {
    None,
    /// Close the window.
    Close,
    /// Show the task: focus its window, or `fg` a job.
    Show(u32),
    /// End the task (`true`: at once, like `kill -f`).
    End(u32, bool),
    /// Make the table again now.
    Refresh,
}

/// Where the columns are for a window `cols` wide, from the left: the end of the Name column,
/// then (start, width) of each column kept, in the order Kind, State, Desk, CPU, Memory, Run time
/// (`None` where it was dropped: Run time goes first, then Memory, CPU and Desk).
pub fn columns(cols: usize) -> (usize, [Option<(usize, usize)>; 6]) {
    const WIDTHS: [usize; 6] = [11, 12, 5, 5, 9, 10];
    // the order columns are dropped in
    const DROP: [usize; 4] = [5, 4, 3, 2];
    // (the scroll column is the last, and a blank one before it)
    let avail = cols.saturating_sub(2);
    let mut kept = [true; 6];
    let used = |kept: &[bool; 6]| (0..6).filter(|&i| kept[i]).map(|i| WIDTHS[i] + 1).sum::<usize>();
    for d in DROP {
        if avail.saturating_sub(NAME_X + used(&kept)) >= NAME_MIN {
            break;
        }
        kept[d] = false;
    }
    let mut at = [None; 6];
    let mut end = avail;
    for i in (0..6).rev().filter(|&i| kept[i]) {
        let start = end.saturating_sub(WIDTHS[i]);
        at[i] = Some((start, WIDTHS[i]));
        end = start.saturating_sub(1);
    }
    (end, at)
}

pub struct Manager {
    pub rows: Vec<Row>,
    pub summary: Summary,
    pub sel: usize,
    pub top: usize,
    pub cols: usize,
    pub height: usize,
    pub prompt: Option<Prompt>,
    /// One line on the last row until the next key.
    pub message: String,
    clicks: DoubleClick,
}

impl Manager {
    pub fn new() -> Manager {
        Manager {
            rows: Vec::new(),
            summary: Summary::default(),
            sel: 0,
            top: 0,
            cols: GRID.0,
            height: GRID.1,
            prompt: None,
            message: String::new(),
            clicks: DoubleClick::new(),
        }
    }

    pub fn set_size(&mut self, cols: usize, rows: usize) {
        self.cols = cols.max(1);
        self.height = rows.max(1);
        self.ensure_visible();
    }

    /// Rows of the list that show.
    pub fn visible(&self) -> usize {
        self.height.saturating_sub(LIST_TOP + 1)
    }

    /// A new table: the chosen task stays chosen if it is still there. A question about a task
    /// that has gone is dropped.
    pub fn set_rows(&mut self, rows: Vec<Row>, summary: Summary) {
        let keep = self.selected().map(|r| r.id);
        self.rows = rows;
        self.summary = summary;
        if let Some(i) = keep.and_then(|id| self.rows.iter().position(|r| r.id == id)) {
            self.sel = i;
        }
        if self.prompt.as_ref().is_some_and(|p| !self.rows.iter().any(|r| r.id == p.id)) {
            self.prompt = None;
            self.message = String::from("that task has ended");
        }
        self.select(self.sel);
    }

    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(self.sel)
    }

    fn ensure_visible(&mut self) {
        let vis = self.visible().max(1);
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + vis {
            self.top = self.sel + 1 - vis;
        }
        self.top = self.top.min(self.rows.len().saturating_sub(vis));
    }

    fn select(&mut self, i: usize) {
        self.sel = i.min(self.rows.len().saturating_sub(1));
        self.ensure_visible();
    }

    fn step(&mut self, by: isize) {
        let at = (self.sel as isize + by).clamp(0, self.rows.len().saturating_sub(1) as isize);
        self.select(at as usize);
    }

    fn scroll(&mut self, by: isize) {
        let vis = self.visible().max(1);
        let max = self.rows.len().saturating_sub(vis);
        self.top = (self.top as isize + by).clamp(0, max as isize) as usize;
        self.sel = self.sel.clamp(self.top, (self.top + vis - 1).min(self.rows.len().saturating_sub(1)));
    }

    /// Asks to end the chosen task, or says why not.
    fn ask_end(&mut self, force: bool) {
        match self.selected() {
            Some(r) if r.protected => {
                self.message = if r.id == 0 {
                    String::from("task 0 is the desktop itself: leave it with Start, Leave desktop")
                } else {
                    String::from("this window cannot end itself: close it with Alt+Q")
                };
            }
            Some(r) => self.prompt = Some(Prompt { id: r.id, force }),
            None => {}
        }
    }

    // --- Keys ---

    pub fn handle(&mut self, key: Key) -> Act {
        if key == Key::Close || key == Key::Ctrl(b'q') {
            return Act::Close;
        }
        if let Some(p) = self.prompt.clone() {
            self.prompt = None;
            return match key {
                Key::Char(b'y' | b'Y') => Act::End(p.id, p.force),
                _ => Act::None,
            };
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
            Key::Enter => return self.show(),
            Key::Delete => self.ask_end(false),
            Key::Char(c) => match c.to_ascii_lowercase() {
                b's' => return self.show(),
                b'k' => self.ask_end(false),
                b'f' => self.ask_end(true),
                b'r' => return Act::Refresh,
                _ => {}
            },
            _ => {}
        }
        Act::None
    }

    fn show(&self) -> Act {
        self.selected().map_or(Act::None, |r| Act::Show(r.id))
    }

    // --- The mouse ---

    /// The task row at text cell (`row`, `col`), and whether the cell is in the scroll column.
    fn hit(&self, row: usize, col: usize) -> Option<usize> {
        if row < LIST_TOP || row >= self.height.saturating_sub(1) || col + 1 >= self.cols {
            return None;
        }
        let line = row - LIST_TOP;
        let i = self.top + line;
        (line < self.visible() && i < self.rows.len()).then_some(i)
    }

    /// A mouse event; `cell` is the cell size in pixels, `now` the tick.
    pub fn mouse(&mut self, event: mouse::Event, cell: (usize, usize), now: u64) -> Act {
        if self.prompt.is_some() {
            return Act::None;
        }
        let (row, col) = event.cell(cell);
        match event.action {
            MouseAction::Down(Button::Left) => {
                self.message.clear();
                if col + 1 == self.cols && row >= LIST_TOP && row + 1 < self.height {
                    let line = row - LIST_TOP;
                    let vis = self.visible();
                    if line == 0 {
                        self.scroll(-1);
                    } else if line + 1 == vis {
                        self.scroll(1);
                    } else {
                        let (at, size) = thumb(self.rows.len(), self.top, vis, vis.saturating_sub(2));
                        let track = line - 1;
                        if track < at {
                            self.scroll(-(vis.saturating_sub(1).max(1) as isize));
                        } else if track >= at + size {
                            self.scroll(vis.saturating_sub(1).max(1) as isize);
                        }
                    }
                } else if let Some(i) = self.hit(row, col) {
                    self.select(i);
                    if self.clicks.press(i, now) {
                        return self.show();
                    }
                } else {
                    self.clicks.reset();
                }
            }
            MouseAction::Wheel(n) => self.scroll(n as isize * 3),
            _ => {}
        }
        Act::None
    }

    // --- Drawing ---

    /// The last row: the question, a message, or the keys.
    pub fn bottom(&self) -> String {
        if let Some(p) = &self.prompt {
            return if p.force { format!("End task {} at once? (y/n)", p.id) } else { format!("End task {}? (y/n)", p.id) };
        }
        if !self.message.is_empty() {
            return self.message.clone();
        }
        String::from("Enter show  Del end task  F force end  R refresh")
    }

    /// The cells of window row `row` (all `cols` of them).
    pub fn cells(&self, row: usize, looks: &Looks) -> Vec<u16> {
        let cols = self.cols;
        let (name_end, at) = columns(cols);
        let mut cells = vec![vga::cell(b' ', looks.bar); cols];
        let put = |cells: &mut [u16], from: usize, end: usize, text: &str, attr: u8| {
            for (i, b) in text.bytes().enumerate() {
                if from + i < end.min(cells.len()) {
                    cells[from + i] = vga::cell(if (0x20..0x7F).contains(&b) { b } else { b'?' }, attr);
                }
            }
        };
        // a field of `width` cells at `from`: cut to fit, then left or right aligned
        let field = |cells: &mut [u16], from: usize, width: usize, text: &str, right: bool, attr: u8| {
            let text = if text.len() > width { &text[..width] } else { text };
            let x = if right { from + width - text.len() } else { from };
            put(cells, x, from + width, text, attr);
        };
        let last = self.height.saturating_sub(1);
        if row == 0 {
            put(&mut cells, 1, cols, &summary_line(&self.summary), looks.bar);
            return cells;
        }
        if row == 1 {
            field(&mut cells, 1, 4, "ID", true, looks.bar);
            put(&mut cells, NAME_X, name_end, "Name", looks.bar);
            for (i, (title, right)) in [("Kind", false), ("State", false), ("Desk", false), ("CPU", true), ("Memory", true), ("Run time", true)].into_iter().enumerate() {
                if let Some((x, w)) = at[i] {
                    field(&mut cells, x, w, title, right, looks.bar);
                }
            }
            return cells;
        }
        if row == last {
            let attr = if self.prompt.is_some() { looks.selected } else { looks.bar };
            put(&mut cells, 1, cols, &self.bottom(), attr);
            return cells;
        }
        let line = row - LIST_TOP;
        let i = self.top + line;
        let r = self.rows.get(i).filter(|_| line < self.visible());
        let attr = if r.is_some() && i == self.sel { looks.selected } else { looks.content };
        cells.fill(vga::cell(b' ', attr));
        if let Some(r) = r {
            field(&mut cells, 1, 4, &format!("{}", r.id), true, attr);
            let width = name_end.saturating_sub(NAME_X);
            let name = if r.name.len() > width && width > 3 { format!("{}...", &r.name[..width - 3]) } else { r.name.clone() };
            put(&mut cells, NAME_X, name_end, &name, attr);
            let desk = r.desk.map_or(String::from("-"), |d| format!("{d}"));
            let values = [
                (String::from(if r.background { "background" } else { "window" }), false),
                (r.state.clone(), false),
                (desk, false),
                (format!("{}%", r.cpu), true),
                (r.memory.clone(), true),
                (run_time(r.ticks), true),
            ];
            for (k, (text, right)) in values.iter().enumerate() {
                if let Some((x, w)) = at[k] {
                    field(&mut cells, x, w, text, *right, attr);
                }
            }
        }
        // the scroll column
        let vis = self.visible();
        if cols > 1 && vis > 0 {
            let (from, size) = thumb(self.rows.len(), self.top, vis, vis.saturating_sub(2));
            let glyph = if line == 0 {
                ARROW_UP
            } else if line + 1 == vis {
                ARROW_DOWN
            } else if (from..from + size).contains(&(line - 1)) {
                THUMB
            } else {
                TRACK
            };
            cells[cols - 1] = vga::cell(glyph, looks.content);
        }
        cells
    }
}

/// A task's CPU time as `h:mm:ss`, from timer ticks.
pub fn run_time(ticks: u64) -> String {
    clock(ticks / pit::TICK_HZ)
}

// --- The tasks ---

/// What `sample` remembers between rounds: each task's ticks and the tick it was taken at.
#[derive(Default)]
pub struct Sampler {
    at: u64,
    ticks: Vec<(u32, u64)>,
}

/// The state column for a task.
fn state_text(t: &task::Info) -> &'static str {
    match t.state {
        _ if t.needs_input => "needs input",
        _ if t.slot == task::current() => "running",
        task::State::Ready => "ready",
        task::State::Sleeping { .. } => "waiting",
        task::State::Dead => "ended",
        task::State::Free => "free",
    }
}

/// The table now: every task but the idle task and those that have ended (they are reaped
/// first, so none shows after it is gone), and the summary line's numbers.
pub fn sample(sampler: &mut Sampler) -> (Vec<Row>, Summary) {
    task::reap();
    let now = pit::ticks();
    let span = now.saturating_sub(sampler.at).max(1);
    let me = task::current();
    let mut rows = Vec::new();
    let mut taken = Vec::new();
    for t in task::list().into_iter().filter(|t| t.state != task::State::Dead) {
        let before = sampler.ticks.iter().find(|(id, _)| *id == t.id).map_or(t.ticks, |&(_, k)| k);
        let cpu = if sampler.at == 0 { 0 } else { (t.ticks.saturating_sub(before) * 100 / span).min(100) as u32 };
        taken.push((t.id, t.ticks));
        rows.push(Row {
            id: t.id,
            slot: t.slot,
            name: t.name.clone(),
            background: t.kind == task::Kind::Job,
            state: String::from(state_text(&t)),
            desk: crate::wm::desktop_of(t.slot),
            cpu,
            memory: paging::memory_of(t.slot).map_or_else(|| String::from("-"), crate::shell::size_text),
            ticks: t.ticks,
            protected: t.slot == task::BOOT || t.slot == me,
        });
    }
    sampler.at = now;
    sampler.ticks = taken;
    let stats = crate::heap::stats();
    let summary = Summary {
        free_mib: stats.free() / (1024 * 1024),
        total_mib: stats.size / (1024 * 1024),
        uptime_secs: pit::uptime_ms() / 1000,
        tasks: rows.len(),
        background: rows.iter().filter(|r| r.background).count(),
    };
    (rows, summary)
}

/// Does what `act` asks for to the tasks. Returns true to close the window.
pub fn apply(m: &mut Manager, act: Act) -> bool {
    match act {
        Act::None => {}
        Act::Close => return true,
        Act::Refresh => {}
        Act::Show(id) => {
            let Some(slot) = task::slot_of(id) else {
                m.message = format!("task {id} has ended");
                return false;
            };
            if task::is_job(slot) {
                task::attach(slot);
            }
            if crate::desktop::is_windowed() {
                crate::wm::request(crate::wm::Request::Show(slot, None));
            } else {
                m.message = String::from("windows are only shown on the windowed desktop");
            }
        }
        Act::End(id, force) => {
            let Some(slot) = task::slot_of(id) else {
                m.message = format!("task {id} has ended");
                return false;
            };
            if slot == task::BOOT || slot == task::current() {
                m.message = String::from("that task cannot be ended here");
            } else if force {
                task::kill(slot);
                m.message = format!("ended task {id} at once");
            } else {
                if task::is_job(slot) {
                    task::close(slot);
                } else {
                    crate::wm::close_task(slot);
                }
                m.message = format!("asked task {id} to close");
            }
        }
    }
    false
}

// --- The window's task ---

/// The Task Manager window's task.
pub fn run() {
    // Clicks, double-clicks and the wheel come here, relative to the window.
    let _grab = mouse::grab(mouse::Use::Pointer);
    let mut m = Manager::new();
    let mut sampler = Sampler::default();
    let mut generation = u64::MAX;
    let mut drawn: Vec<Vec<u16>> = Vec::new();
    let mut due = 0;
    loop {
        if console::generation() != generation {
            generation = console::generation();
            console::set_cursor_visible(false);
            m.set_size(console::cols(), console::rows());
            drawn.clear();
        }
        if pit::ticks() >= due {
            due = pit::ticks() + REFRESH_TICKS;
            let (rows, summary) = sample(&mut sampler);
            m.set_rows(rows, summary);
        }
        draw(&m, &mut drawn);
        let Some(key) = input::read_key_until(|| console::generation() != generation || pit::ticks() >= due) else { continue };
        let act = match key {
            Key::Mouse(event) => m.mouse(event, console::cell_px(), pit::ticks()),
            key => m.handle(key),
        };
        let refresh = act == Act::Refresh;
        if apply(&mut m, act) {
            return;
        }
        if refresh {
            due = 0;
        }
    }
}

/// Draws the rows that changed (only the changed part of each).
fn draw(m: &Manager, drawn: &mut Vec<Vec<u16>>) {
    let looks = Looks::current();
    let rows = m.height.min(console::rows());
    if drawn.len() != rows {
        *drawn = vec![Vec::new(); rows];
    }
    for row in 0..rows {
        let cells = m.cells(row, &looks);
        if let Some((c0, c1)) = crate::paint::changed_span(&drawn[row], &cells) {
            console::draw_cells_at(row, c0, &cells[c0..c1]);
            drawn[row] = cells;
        }
    }
}
