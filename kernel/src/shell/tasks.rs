//! Desktop and task commands: desktop, start, tasks, jobs, fg, kill, exit; and starting
//! background jobs (`clock &`, see `job.rs`).

use super::{find_command, Args, CmdError, CmdResult, Pager, Shell};
use crate::{console, desktop, fs, input, job, paging, program, task};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use kfs::FileType;

pub(super) fn cmd_desktop(_: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    if !a.pos.is_empty() {
        return Err(CmdError::Usage);
    }
    if task::is_job(task::current()) {
        return Err("the desktop cannot start from a background job".into());
    }
    desktop::run(a.has('t'))?;
    // Leaving closed the windows, not the jobs.
    match task::running_jobs() {
        0 => {}
        1 => writeln!(out, "1 background job keeps running (jobs)")?,
        n => writeln!(out, "{n} background jobs keep running (jobs)")?,
    }
    Ok(())
}

fn need_desktop() -> CmdResult {
    if desktop::is_active() {
        Ok(())
    } else {
        Err("the desktop is not running (start it with 'desktop')".into())
    }
}

pub(super) fn cmd_start(shell: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    need_desktop()?;
    let slot = match a.pos.split_first() {
        None => desktop::open_terminal(&shell.cwd)?,
        Some((file, args)) => {
            // A file, or a program found by name the way the shell finds it ("start clock").
            let mut path = shell.path(file);
            if fs::with(|fs| fs.stat(&path)).is_err() {
                path = shell.find_runnable(file).unwrap_or(path);
            }
            desktop::open(&path, args, &shell.cwd, a.has('e'))?
        }
    };
    writeln!(out, "started task {}", task::id_of(slot))?;
    Ok(())
}

impl Shell {
    /// Starts a background job: `words` are a program or script and its arguments, as typed before
    /// a trailing `&` (`start x` and `run x` mean `x`), found the way the shell finds a name. A
    /// program gets its program slot now, so the one that does not fit is refused here. Returns
    /// the job's task id and its name (what was typed, without the folders).
    pub(crate) fn start_job(&self, words: &[&str]) -> Result<(u32, String), CmdError> {
        let mut words = words;
        if words.len() > 1 && matches!(words[0], "start" | "run") && !words[1].starts_with('-') {
            words = &words[1..];
        }
        let Some((&name, args)) = words.split_first() else {
            return Err("nothing to run in the background".into());
        };
        if find_command(name).is_some() {
            return Err(CmdError::Message(alloc::format!(
                "{name} is a command: only programs (.vex, .asm) and scripts (.v) run in the background"
            )));
        }
        let path = match self.find_runnable(name) {
            Some(path) => path,
            None if fs::with(|fs| fs.stat(&self.path(name))).is_ok() => {
                return Err(CmdError::Message(alloc::format!(
                    "{name}: only programs (.vex, .asm) and scripts (.v) run in the background"
                )))
            }
            None => return Err(CmdError::Message(alloc::format!("no such program: {name}"))),
        };
        if matches!(FileType::from_name(&path), FileType::Exe | FileType::Asm) && paging::window_size() == 0 {
            return Err(program::no_window_error());
        }
        let title = String::from(name.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(name));
        let args: Vec<String> = args.iter().map(|&a| String::from(a)).collect();
        let cwd = self.cwd.clone();
        let (_, id) = task::spawn_job(&title, move || job::run(&path, &args, &cwd))?;
        Ok((id, title))
    }
}

/// The STATE column of `tasks` and `jobs` for a task that runs.
fn state_of(t: &task::Info) -> &'static str {
    match t.state {
        _ if t.needs_input => "needs input",
        _ if t.slot == task::current() => "running",
        task::State::Ready => "ready",
        task::State::Sleeping { .. } => "waiting",
        task::State::Dead => "ended",
        task::State::Free => "free",
    }
}

/// The MEMORY column: the memory a task's program has touched, if it runs one.
fn memory_of(slot: usize) -> String {
    match paging::memory_of(slot) {
        Some(bytes) => size_text(bytes),
        None => String::from("-"),
    }
}

/// A size in KiB, MiB or GiB (rounded up), at most 7 characters for a column.
pub fn size_text(bytes: u64) -> String {
    let up = |b: u64, shift: u32| (b + (1 << shift) - 1) >> shift;
    match bytes {
        b if up(b, 20) >= 1000 => alloc::format!("{} GiB", up(b, 30)),
        b if up(b, 10) >= 1000 => alloc::format!("{} MiB", up(b, 20)),
        b => alloc::format!("{} KiB", up(b, 10)),
    }
}

pub(super) fn cmd_tasks(_: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    if !a.pos.is_empty() {
        return Err(CmdError::Usage);
    }
    let foreground = task::foreground();
    writeln!(out, "    ID  STATE        MEMORY  DESK  NAME")?;
    for t in task::list() {
        let state = state_of(&t);
        let memory = memory_of(t.slot);
        let desk = match crate::wm::desktop_of(t.slot) {
            Some(d) => alloc::format!("{d}"),
            None => String::from("-"),
        };
        let mark = if t.slot == foreground { '*' } else { ' ' };
        let job = if t.kind == task::Kind::Job { " &" } else { "" };
        writeln!(out, "  {mark}{:>3}  {state:<12} {memory:<7} {desk:<5} {}{job}", t.id, t.name)?;
    }
    writeln!(out, "(* = in front; MEMORY = the memory a running program uses)")?;
    writeln!(out, "(DESK = the number of the desktop its window is on)")?;
    writeln!(out, "(a name ending in & is a background job: see 'jobs')")?;
    Ok(())
}

pub(super) fn cmd_jobs(_: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    if !a.pos.is_empty() {
        return Err(CmdError::Usage);
    }
    if a.count_of("oc") > 1 {
        return Err("jobs: -o and -c do not go together".into());
    }
    let mut out = Pager::new(out, a.has('p'));
    if let Some(id) = a.num('o')? {
        let id = u32::try_from(id).map_err(|_| CmdError::Message(alloc::format!("no task {id}")))?;
        let mut text = crate::heap::try_with_capacity(job::OUTPUT).ok_or("not enough memory")?;
        if console::output_since(id, 0, &mut text).is_none() {
            return Err(CmdError::Message(match task::slot_of(id) {
                Some(_) => alloc::format!("task {id} is not a background job"),
                None => alloc::format!("no output kept for task {id} (jobs keep it until 8 more have ended, or 'jobs -c')"),
            }));
        }
        out.write_str(&String::from_utf8_lossy(&text))?;
        return Ok(());
    }
    if a.has('c') {
        let n = task::forget_finished_jobs();
        console::forget_outputs();
        writeln!(out, "forgot {n} job{} that had ended", if n == 1 { "" } else { "s" })?;
        return Ok(());
    }
    let (running, ended) = job::listing();
    if running.is_empty() && ended.is_empty() {
        writeln!(out, "no background jobs (a trailing & starts one, e.g. 'clock &')")?;
        return Ok(());
    }
    writeln!(out, "    ID  STATE        RUN TIME  MEMORY  NAME")?;
    for t in &running {
        let state = state_of(t);
        let time = job::run_time(t.ticks);
        let memory = memory_of(t.slot);
        writeln!(out, "  {:>4}  {state:<12} {time:>8}  {memory:<7} {}", t.id, t.name)?;
    }
    for f in &ended {
        let state = job::ended_state(f.exit);
        let time = job::run_time(f.ticks);
        writeln!(out, "  {:>4}  {state:<12} {time:>8}  {:<7} {}", f.id, "-", f.name())?;
    }
    Ok(())
}

pub(super) fn cmd_fg(_: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    let [arg] = a.pos[..] else { return Err(CmdError::Usage) };
    let id: u32 = arg.parse().map_err(|_| CmdError::Message(alloc::format!("not a task id: {arg}")))?;
    if task::is_job(task::current()) {
        return Err("a background job cannot bring another one to the front".into());
    }
    let Some(slot) = task::slot_of(id) else {
        return Err(CmdError::Message(match console::output_total(id) {
            Some(_) => alloc::format!("task {id} has ended ('jobs -o {id}' prints its output)"),
            None => alloc::format!("no task {id}"),
        }));
    };
    if !task::is_job(slot) {
        return Err(CmdError::Message(alloc::format!("task {id} is not a background job (fg shows jobs started with &)")));
    }
    let name = task::name_of(slot);
    if desktop::is_windowed() {
        // A window on the job's own screen, with the keyboard; closing it detaches the job again.
        task::attach(slot);
        crate::wm::request(crate::wm::Request::Show(slot, None));
        writeln!(out, "task {id} ({name}) is in a window now; closing the window leaves it running")?;
        return Ok(());
    }
    follow_output(id, &name, out)
}

/// `fg` outside the windowed desktop: the job's output so far (a screenful) and what it prints
/// next, in this terminal, until a key is pressed (the job gets no keys here) or it ends.
fn follow_output(id: u32, name: &str, out: &mut dyn Write) -> CmdResult {
    let mut text: Vec<u8> = crate::heap::try_with_capacity(job::OUTPUT).ok_or("not enough memory")?;
    let Some(mut seen) = console::output_since(id, 0, &mut text) else {
        return Err(CmdError::Message(alloc::format!("task {id} has no output kept")));
    };
    writeln!(out, "-- task {id} ({name}); any key goes back to the shell --")?;
    let rows = console::rows().saturating_sub(3).max(1);
    // Whether the last line written is complete (the footer starts a line of its own).
    let mut whole = true;
    let mut write = |out: &mut dyn Write, text: &[u8]| -> CmdResult {
        if let Some(&last) = text.last() {
            out.write_str(&String::from_utf8_lossy(text))?;
            whole = last == b'\n';
        }
        Ok(())
    };
    write(out, job::last_lines(&text, rows))?;
    // (by id: once it has ended its slot may soon be another task's)
    let alive = || task::slot_of(id).is_some();
    let footer = loop {
        let key = input::read_key_until(|| console::output_total(id) != Some(seen) || !alive());
        text.clear();
        if let Some(total) = console::output_since(id, seen, &mut text) {
            seen = total;
            write(out, &text)?;
        }
        if key.is_some() {
            break alloc::format!("-- back to the shell; task {id} keeps running --");
        }
        if !alive() {
            break alloc::format!("-- task {id} has ended --");
        }
    };
    if !whole {
        writeln!(out)?;
    }
    writeln!(out, "{footer}")?;
    Ok(())
}

pub(super) fn cmd_kill(_: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    if a.pos.is_empty() {
        return Err(CmdError::Usage);
    }
    for &arg in &a.pos {
        let id: u32 = arg.parse().map_err(|_| CmdError::Message(alloc::format!("not a task id: {arg}")))?;
        let slot = task::slot_of(id).ok_or_else(|| CmdError::Message(alloc::format!("no task {id}")))?;
        if slot == task::BOOT {
            return Err(CmdError::Message(alloc::format!("task {id} is the {}; it cannot be closed", task::name_of(slot))));
        }
        if slot == task::current() {
            return Err("to close this terminal, use 'exit'".into());
        }
        if a.has('f') {
            task::kill(slot);
            writeln!(out, "killed task {id}")?;
        } else {
            task::close(slot);
            writeln!(out, "asked task {id} to close")?;
        }
    }
    Ok(())
}

pub(super) fn cmd_exit(shell: &mut Shell, a: &Args, _: &mut dyn Write) -> CmdResult {
    if !a.pos.is_empty() {
        return Err(CmdError::Usage);
    }
    if task::current() == task::BOOT {
        return Err("this is the boot shell, which cannot be closed (exit closes desktop terminals)".into());
    }
    shell.exiting = true;
    Ok(())
}
