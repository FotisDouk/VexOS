//! Screen commands: display (the screen mode) and theme (colors and other looks).

use super::{Args, CmdError, CmdResult, Pager, Shell};
use crate::display::{self, Request};
use crate::input::{self, Key};
use crate::theme::{self, Theme, ITEMS, OPTIONS, PRESETS};
use crate::vga::Color;
use crate::viewer::Viewer;
use crate::wm::wallpaper;
use crate::{console, pit, task};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// `view` and `gview`: opens the picture (errors are reported before the screen is touched) and
/// runs the viewer until the user leaves. On the windowed desktop `gview` opens in a window of
/// its own and the prompt comes back at once; `view` stays in the terminal.
fn show_picture(shell: &Shell, a: &Args, gview: bool) -> CmdResult {
    let name = if gview { "gview" } else { "view" };
    let [file] = a.pos[..] else { return Err(CmdError::Usage) };
    let path = shell.path(file);
    let window = gview && crate::desktop::launch::in_window();
    // In a window gview draws real pixels into the window's own pixel layer.
    let viewer = Viewer::open(&path, gview, !a.has('n'))
        .map_err(|e| CmdError::Message(format!("{name}: {file}: {e}")))?;
    if window {
        crate::desktop::launch::spawn_sized(crate::desktop::launch::file_name(&path), Some(crate::desktop::launch::VIEWER_GRID), move || viewer.run())?;
    } else {
        viewer.run();
    }
    Ok(())
}

pub(super) fn cmd_view(shell: &mut Shell, a: &Args, _: &mut dyn Write) -> CmdResult {
    show_picture(shell, a, false)
}

pub(super) fn cmd_gview(shell: &mut Shell, a: &Args, _: &mut dyn Write) -> CmdResult {
    show_picture(shell, a, true)
}

/// `paint [-s WxH] [file]`: opens (or starts) the picture and runs paint until the user leaves.
/// Errors are reported before the screen is touched. On the windowed desktop paint opens in a
/// window of its own and the prompt comes back at once.
pub(super) fn cmd_paint(shell: &mut Shell, a: &Args, _: &mut dyn Write) -> CmdResult {
    let file = match a.pos[..] {
        [] => None,
        [file] => Some(file),
        _ => return Err(CmdError::Usage),
    };
    let size = match a.value('s') {
        None => None,
        Some(text) => Some(
            crate::paint::parse_size(text).ok_or_else(|| CmdError::Message(format!("paint: {}", crate::paint::SIZE_ERROR)))?,
        ),
    };
    let paint = crate::paint::Paint::open(&shell.cwd, file, size).map_err(|e| CmdError::Message(format!("paint: {e}")))?;
    if crate::desktop::launch::in_window() {
        crate::desktop::launch::spawn_sized("paint", Some(crate::desktop::launch::PAINT_GRID), move || paint.run())?;
    } else {
        paint.run();
    }
    Ok(())
}

/// `3d [scene]`: opens the 3D Demo in a window of its own (the windowed desktop only; the prompt
/// comes back at once).
pub(super) fn cmd_3d(_: &mut Shell, a: &Args, _: &mut dyn Write) -> CmdResult {
    use crate::demo3d::Scene;
    let scene = match a.pos[..] {
        [] => Scene::Cube,
        [name] => Scene::from_name(name)
            .ok_or_else(|| CmdError::Message(format!("3d: {name}: not a scene (cube, pyramid, torus, sphere, texture, or 1 to 5)")))?,
        _ => return Err(CmdError::Usage),
    };
    crate::desktop::launch::open_demo3d(scene)?;
    Ok(())
}

/// `model [-w] <file.obj>`: opens the model in a window of its own (the windowed desktop only;
/// the prompt comes back at once).
pub(super) fn cmd_model(shell: &mut Shell, a: &Args, _: &mut dyn Write) -> CmdResult {
    let [file] = a.pos[..] else { return Err(CmdError::Usage) };
    crate::desktop::launch::open_model(&shell.path(file), a.has('w'))?;
    Ok(())
}

/// How long `display` waits for the answer to "keep this mode?" before going back.
const KEEP_SECONDS: u64 = 15;

fn describe_request(request: Request) -> String {
    match request {
        Request::Graphics { scale, .. } => format!("{} at {scale}%", display::mode_name(request)),
        Request::Text { .. } => format!("{} (VGA text mode)", display::mode_name(request)),
    }
}

fn show_mode(out: &mut dyn Write) -> CmdResult {
    writeln!(out, "Now:         {}", display::mode().describe())?;
    let start = match display::saved() {
        Some(Ok(request)) => describe_request(request),
        Some(Err(e)) => format!("{} has a problem: {e}", display::CONFIG_PATH),
        None => String::from("text (VGA text mode; nothing saved)"),
    };
    writeln!(out, "At start-up: {start}")?;
    if let Some((w, h)) = display::preferred_resolution() {
        writeln!(out, "The monitor prefers {w}x{h} ('display native').")?;
    }
    writeln!(out, "'display -l' lists resolutions; e.g. 'display 1920x1080 -s 150' switches.")?;
    Ok(())
}

/// Common resolutions by aspect ratio, each with whether this computer can show it.
fn list_common(out: &mut dyn Write) -> CmdResult {
    writeln!(out, "Text modes: text (80x25), text50 (80x50). Graphics resolutions:")?;
    for (ratio, sizes) in display::COMMON {
        write!(out, "  {ratio:<7}")?;
        for &(w, h) in sizes.iter() {
            write!(out, " {:<10}", format!("{w}x{h}"))?;
        }
        writeln!(out)?;
        write!(out, "  {:<7}", "")?;
        for &(w, h) in sizes.iter() {
            let status = match display::plan(w, h) {
                Ok(plan) if plan.size() == (w, h) => "yes",
                Ok(_) => "framed",
                Err(_) => "-",
            };
            write!(out, " {status:<10}")?;
        }
        writeln!(out)?;
    }
    writeln!(out, "yes: shown exactly. framed: in the middle of a larger mode, with black")?;
    writeln!(out, "around it. -: not possible. Any other size works the same way:")?;
    writeln!(out, "'display <width>x<height>'.")?;
    if let Some((w, h)) = display::direct_limits() {
        writeln!(out, "This display can be set to any size up to {w}x{h}, as video memory allows.")?;
    }
    writeln!(out, "Scale (-s): 100 to 800 percent. At 100% a character is 8x16 pixels, so")?;
    writeln!(out, "1920x1080 gives 240x67 characters; at 200%, 120x33.")?;
    Ok(())
}

/// Every graphics mode of the video BIOS that the system can use.
fn list_vbe(out: &mut dyn Write) -> CmdResult {
    let (modes, version, memory) = display::vbe_modes();
    if modes.is_empty() {
        writeln!(out, "The video BIOS offers no graphics mode the system can use (VBE 2.0 or later")?;
        writeln!(out, "with a linear framebuffer, 15 to 32 bits per pixel).")?;
    } else {
        writeln!(
            out,
            "VBE {}.{}, {} MiB of video memory at {:#x}, {} usable modes:",
            version >> 8,
            version & 0xFF,
            memory >> 20,
            modes[0].base,
            modes.len()
        )?;
        for row in modes.chunks(3) {
            for m in row {
                write!(out, "  {:#06x} {:>5}x{:<5} {:>2}-bit", m.number, m.width, m.height, m.bpp)?;
            }
            writeln!(out)?;
        }
    }
    if let Some((w, h)) = display::direct_limits() {
        writeln!(out, "Bochs display interface (QEMU, Bochs, VirtualBox): any size up to {w}x{h}.")?;
    }
    Ok(())
}

/// Asks whether to keep the new mode; no answer in time counts as no.
fn ask_keep(out: &mut dyn Write) -> Result<bool, CmdError> {
    write!(out, "Keep this mode? (y/n; going back in {KEEP_SECONDS} s) ")?;
    let deadline = pit::uptime_ms() + KEEP_SECONDS * 1000;
    let key = input::read_key_until(|| pit::uptime_ms() >= deadline);
    let keep = matches!(key, Some(Key::Char(b'y' | b'Y')));
    writeln!(out, "{}", if keep { "y" } else if key.is_none() { "(no answer)" } else { "n" })?;
    Ok(keep)
}

pub(super) fn cmd_display(_: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    if a.has('a') {
        return list_vbe(out);
    }
    if a.has('l') {
        return list_common(out);
    }
    let scale = match a.value('s') {
        None => None,
        Some(v) => Some(
            v.trim_end_matches('%')
                .parse::<u32>()
                .map_err(|_| CmdError::Message(format!("-s: not a scale in percent: {v}")))?,
        ),
    };
    let current = display::mode();
    let request = match (&a.pos[..], scale) {
        ([], None) => return show_mode(out),
        ([], Some(scale)) => match current.request {
            Request::Graphics { width, height, .. } => Request::Graphics { width, height, scale },
            Request::Text { .. } => {
                return Err("a scale is for graphics modes: give one too, e.g. 'display 1920x1080 -s 150'".into())
            }
        },
        ([name], scale) => {
            let scale = scale.unwrap_or_else(display::last_scale);
            if name.eq_ignore_ascii_case("native") {
                let (width, height) =
                    display::preferred_resolution().ok_or("the monitor does not say which resolution it prefers")?;
                Request::Graphics { width, height, scale }
            } else {
                display::parse_mode(name, scale)?
            }
        }
        _ => return Err(CmdError::Usage),
    };
    // On the windowed desktop: graphics modes only, big enough for it, and no question (the
    // desktop shows the new mode at once).
    let windowed = crate::wm::is_running();
    if windowed {
        match request {
            Request::Text { .. } => return Err("leave the desktop first".into()),
            Request::Graphics { width, height, scale } => {
                if !crate::wm::geom::Metrics::new(width as i32, height as i32, scale).big_enough() {
                    return Err("needs at least 400x300 u: use a larger size or a smaller scale".into());
                }
                let free = crate::heap::largest_free();
                if crate::wm::run::needs(width as usize, height as usize) > free {
                    return Err(format!("not enough memory for the desktop at {width}x{height}").into());
                }
            }
        }
    }
    let mode = console::set_display(request)?;
    writeln!(out, "{}", mode.describe())?;
    if !windowed && !a.has('f') && !ask_keep(out)? {
        console::set_display(current.request)?;
        writeln!(out, "Back to {}", display::mode().describe())?;
        return Ok(());
    }
    if !a.has('n') {
        display::save(request)?;
        writeln!(out, "Saved: used at every start ({}).", display::CONFIG_PATH)?;
    }
    Ok(())
}

fn list_theme(out: &mut dyn Write, look: &Theme) -> CmdResult {
    writeln!(out, "Colors ('theme <item> <color> [on <background>]'):")?;
    for info in ITEMS {
        let value = look.value(info.name).unwrap_or_default();
        writeln!(out, "  {:<18} {value:<23} {}", info.name, info.about)?;
    }
    writeln!(out, "What the colors look like ('theme palette.<color> #rrggbb' or 'default'):")?;
    for row in Color::ALL.chunks(3) {
        for (name, _) in row {
            let value = look.value(&format!("palette.{name}")).unwrap_or_default();
            write!(out, "  {name:<10} {value:<9}")?;
        }
        writeln!(out)?;
    }
    writeln!(out, "Options ('theme <option> <value>'):")?;
    for (name, values, about) in OPTIONS {
        let value = look.value(name).unwrap_or_default();
        writeln!(out, "  {name:<18} {value:<10} {about} ({})", values.replace(' ', " or "))?;
    }
    let presets: Vec<&str> = PRESETS.iter().map(|(n, _)| *n).collect();
    writeln!(out, "Ready-made looks ('theme preset <name>'): {}", presets.join(" "))?;
    writeln!(out, "Changes are saved in {} and used at every start.", theme::CONFIG_PATH)?;
    Ok(())
}

/// Why the wallpaper picture would leave the desktop black, if it would: it is read and its
/// memory counted as the desktop's manager does before decoding it (`wallpaper::check`).
/// Off the desktop only: on it, its manager is the only task that reads the picture.
fn wallpaper_check(look: &Theme) -> Option<String> {
    let path = look.wallpaper.path()?;
    wallpaper::check(path).err().map(|e| wallpaper::problem(path, &e))
}

/// True on the windowed desktop, in any task but its manager: there the manager's result is
/// the answer (`desktop_wallpaper`).
fn manager_decides() -> bool {
    crate::wm::is_running() && crate::desktop::manager() != Some(task::current())
}

/// On the windowed desktop: why its manager left the desktop black for `look`'s wallpaper
/// (`Some(None)`: the picture shows, or there is none). The manager may still be making it (a
/// big file takes seconds), so this waits for the result. `None` if there is none to wait for
/// (see `manager_decides`), or none came: the setting changed again, Ctrl-C, or 30 s passed.
fn desktop_wallpaper(look: &Theme) -> Option<Option<String>> {
    let me = task::current();
    let deadline = pit::uptime_ms().saturating_add(30_000);
    while manager_decides() {
        let now = theme::current();
        if (now.wallpaper, now.wallpaper_mode) != (look.wallpaper, look.wallpaper_mode) {
            return None;
        }
        if let Some(made) = wallpaper::result(look.wallpaper, look.wallpaper_mode) {
            return Some(look.wallpaper.path().zip(made).map(|(path, e)| wallpaper::problem(path, &e)));
        }
        if pit::uptime_ms() > deadline || task::break_pending(me) || task::close_requested(me) {
            return None;
        }
        pit::sleep_ms(20);
    }
    None
}

pub(super) fn cmd_theme(sh: &mut Shell, a: &Args, out: &mut dyn Write) -> CmdResult {
    let mut out = Pager::new(out, a.has('p'));
    let mut look = theme::current();
    let changed = match a.pos[..] {
        [] if a.has('r') => {
            look = Theme::DEFAULT;
            String::from("the vex looks")
        }
        [] => return list_theme(&mut out, &look),
        _ if a.has('r') => return Err(CmdError::Usage),
        ["preset"] => return Err("which preset? (see 'theme')".into()),
        ["preset", name] => {
            let names: Vec<&str> = PRESETS.iter().map(|(n, _)| *n).collect();
            look = theme::preset(name)
                .ok_or_else(|| CmdError::Message(format!("no preset {name}; there are: {}", names.join(" "))))?;
            format!("the {name} looks")
        }
        [name] => {
            let value = look.value(name).ok_or_else(|| CmdError::Message(format!("unknown setting: {name} (see 'theme')")))?;
            writeln!(out, "{name} {value}")?;
            if name.eq_ignore_ascii_case("wallpaper") {
                // on the desktop its manager's result; the file is not read here
                let problem = if manager_decides() { desktop_wallpaper(&look).flatten() } else { wallpaper_check(&look) };
                if let Some(problem) = problem {
                    writeln!(out, "{problem}")?;
                }
            }
            return Ok(());
        }
        [name, ref value @ ..] => {
            // a wallpaper picture's path is taken from the current folder
            let keyword = matches!(value, [w] if w.eq_ignore_ascii_case("none") || w.eq_ignore_ascii_case("default") || w.eq_ignore_ascii_case("eye"));
            let (full, one): (String, [&str; 1]);
            let value: &[&str] = if name.eq_ignore_ascii_case("wallpaper") && !keyword {
                full = sh.path(&value.join(" "));
                one = [full.as_str()];
                &one
            } else {
                value
            };
            look.set(name, value)?;
            format!("{name} {}", look.value(name).unwrap_or_default())
        }
    };
    // A picture that cannot be shown is kept (it may be put there later), but said at once.
    // In the shell the check is the answer. On the desktop the file is not read here at all:
    // its manager reads it as soon as it sees the new setting (or may still be reading the
    // one before), and two reads that each passed the free-memory check could together run
    // out of memory.
    let about_wallpaper = matches!(a.pos.first(), Some(n) if n.eq_ignore_ascii_case("wallpaper") || n.eq_ignore_ascii_case("wallpaper.mode"));
    let checked = if about_wallpaper && !manager_decides() { wallpaper_check(&look) } else { None };
    theme::apply(look);
    if a.has('n') {
        writeln!(out, "Now {changed} (not saved)")?;
    } else {
        theme::save()?;
        writeln!(out, "Now {changed} (saved)")?;
    }
    // On the desktop what its manager made of it is the answer: only it knows what fits beside
    // the desktop's own buffers. A wait cut short (Ctrl-C, 30 s) says nothing more.
    let problem = if about_wallpaper { desktop_wallpaper(&look).unwrap_or(checked) } else { None };
    if let Some(problem) = problem {
        writeln!(out, "{problem}")?;
    }
    Ok(())
}
