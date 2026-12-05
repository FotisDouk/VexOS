//! Self-tests for opening apps in windows (`launch.rs`), the Files window and the editor's
//! `Save as:`. They run in the test build only (`selftest::test_only`); the ones that write to
//! the disk or start the windowed desktop are also compiled only there.

use super::files::{self, Act, Entry, Files, Hit, Looks, Prompt};
use super::launch;
use crate::editor::Editor;
use crate::input::{Key, Named, MOD_ALT, MOD_SHIFT};
use crate::mouse::{self, Button};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use kfs::FileType;

/// Where commands open their apps, the names they get, and the Files window's title.
pub fn launching() {
    // Outside the desktop every command runs where it was typed.
    assert!(!launch::in_window(), "no window outside the desktop");
    assert_eq!(launch::file_name("/docs/index.txt"), "index.txt");
    assert_eq!(launch::file_name("notes.txt"), "notes.txt");
    assert_eq!(launch::file_name("/"), "/");
    assert_eq!(launch::files_title("/pictures"), "/pictures - Files");
}

/// The editor's untitled buffer and `Save as:`, as far as it goes without writing.
pub fn untitled_editor() {
    let mut ed = Editor::untitled("/");
    assert_eq!(ed.path(), None);
    let keys = |ed: &mut Editor, keys: &[Key]| {
        for &k in keys {
            assert!(ed.handle(k), "editor quit early at {k:?}");
        }
    };
    keys(&mut ed, &[Key::Char(b'h'), Key::Char(b'i')]);
    assert!(ed.is_modified());

    // Ctrl-S asks for a name; typing and Backspace edit it; Esc saves nothing.
    keys(&mut ed, &[Key::Ctrl(b's')]);
    assert_eq!(ed.save_as_prompt(), Some(""));
    keys(&mut ed, &[Key::Char(b'a'), Key::Char(b'b'), Key::Backspace, Key::Up, Key::Ctrl(b'g')]);
    assert_eq!(ed.save_as_prompt(), Some("a"), "the prompt takes the keys");
    assert_eq!(ed.question(80).as_deref(), Some(" Save as: a"));
    assert_eq!(ed.text(), b"hi\n", "the text is untouched");
    keys(&mut ed, &[Key::Escape]);
    assert_eq!(ed.save_as_prompt(), None);
    assert_eq!(ed.message(), "Not saved");
    assert!(ed.is_modified() && ed.path().is_none());

    // A long name shows its end.
    keys(&mut ed, &[Key::Ctrl(b'o')]);
    for c in b"abcdefghijklmnopqrstuvwxyz" {
        keys(&mut ed, &[Key::Char(*c)]);
    }
    assert_eq!(ed.question(20).as_deref(), Some(" Save as: rstuvwxyz"));

    // No name, a folder: nothing is written, the editor says why.
    keys(&mut ed, &[Key::Escape, Key::Ctrl(b's'), Key::Char(b' '), Key::Enter]);
    assert_eq!(ed.message(), "Not saved: no name given");
    keys(&mut ed, &[Key::Ctrl(b's')]);
    for c in b"docs" {
        keys(&mut ed, &[Key::Char(*c)]);
    }
    keys(&mut ed, &[Key::Enter]);
    assert_eq!(ed.message(), "Not saved: /docs is a folder", "relative names are in the editor's folder");
    assert_eq!(ed.path(), None);

    // An existing file asks first; No goes back to the prompt with the name.
    keys(&mut ed, &[Key::Ctrl(b's')]);
    for c in b"/docs/index.txt" {
        keys(&mut ed, &[Key::Char(*c)]);
    }
    keys(&mut ed, &[Key::Enter]);
    assert_eq!(ed.replace_question(), Some("/docs/index.txt"));
    assert!(ed.question(80).is_some_and(|q| q.contains("/docs/index.txt exists: replace? (y/n)")));
    keys(&mut ed, &[Key::Char(b'x'), Key::Enter]);
    assert_eq!(ed.replace_question(), Some("/docs/index.txt"), "only y and n answer");
    keys(&mut ed, &[Key::Char(b'n')]);
    assert_eq!(ed.replace_question(), None);
    assert_eq!(ed.save_as_prompt(), Some("/docs/index.txt"));

    // Quitting (the window's close sends Ctrl-Q) ends the question and warns as usual.
    keys(&mut ed, &[Key::Ctrl(b'q')]);
    assert_eq!(ed.save_as_prompt(), None);
    assert!(!ed.handle(Key::Ctrl(b'q')), "the second Ctrl-Q quits without saving");

    // An untitled buffer with nothing typed quits at once; Close always does.
    let mut ed = Editor::untitled("/");
    assert!(!ed.handle(Key::Ctrl(b'q')));
    let mut ed = Editor::untitled("/");
    assert!(ed.handle(Key::Ctrl(b's')));
    assert!(!ed.handle(Key::Close));
}

/// `Save as:` writing a new file, then replacing it after `y`.
#[cfg(feature = "qemu-test")]
pub fn editor_save_as() {
    use crate::fs;
    const NAME: &str = "/st-saveas.txt";
    let _ = fs::with(|fs| fs.remove(NAME, false));
    let type_in = |ed: &mut Editor, text: &[u8]| {
        for &c in text {
            assert!(ed.handle(if c == b'\n' { Key::Enter } else { Key::Char(c) }));
        }
    };
    let mut ed = Editor::untitled("/");
    type_in(&mut ed, b"one");
    assert!(ed.handle(Key::Ctrl(b's')));
    type_in(&mut ed, b"st-saveas.txt\n");
    assert_eq!(ed.path(), Some(NAME), "a relative name is in the editor's folder");
    assert!(!ed.is_modified());
    assert!(ed.message().starts_with("Saved 4 bytes"), "{}", ed.message());
    assert_eq!(fs::with(|fs| fs.read(NAME)).unwrap(), b"one\n");
    // Now it has a file: Ctrl-S saves without asking.
    type_in(&mut ed, b"!");
    assert!(ed.handle(Key::Ctrl(b's')));
    assert_eq!(ed.save_as_prompt(), None);
    assert_eq!(fs::with(|fs| fs.read(NAME)).unwrap(), b"one!\n");

    // A second buffer saved under the same name asks, and y replaces the file.
    let mut ed = Editor::untitled("/docs");
    type_in(&mut ed, b"two");
    assert!(ed.handle(Key::Ctrl(b's')));
    type_in(&mut ed, NAME.as_bytes());
    type_in(&mut ed, b"\n");
    assert_eq!(ed.replace_question(), Some(NAME));
    assert_eq!(fs::with(|fs| fs.read(NAME)).unwrap(), b"one!\n", "nothing written before the answer");
    assert!(ed.handle(Key::Char(b'y')));
    assert_eq!(ed.path(), Some(NAME));
    assert_eq!(fs::with(|fs| fs.read(NAME)).unwrap(), b"two\n");
    fs::with(|fs| fs.remove(NAME, false)).unwrap();
}

// --- On the real windowed desktop (QEMU only) ---

#[cfg(feature = "qemu-test")]
mod live {
    use super::super::launch::{launch, Launch, FILES_GRID};
    use crate::wm::run::Manager;
    use crate::{console, fs, keyboard, pit, task};
    use alloc::string::String;

    /// Scancodes as if typed (interrupts off, as the IRQ handler would be).
    fn scancodes(codes: &[u8]) {
        for &c in codes {
            let restore = crate::cpu::interrupts_enabled();
            crate::cpu::cli();
            keyboard::scancode_in(c);
            if restore {
                crate::cpu::sti();
            }
        }
    }

    /// A key's scancode (set 1): lower-case letters, digits, `-=[];'`\,./`, space, Enter.
    fn code(c: u8) -> u8 {
        const ROW: &[u8] = b"\0\x1b1234567890-=\x08\tqwertyuiop[]\n\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
        ROW.iter().position(|&b| b == c).expect("a key") as u8
    }

    fn type_text(text: &str) {
        for b in text.bytes() {
            let c = code(b);
            scancodes(&[c, c | 0x80]);
        }
    }

    fn alt(c: u8) {
        let k = code(c);
        scancodes(&[0x38, k, k | 0x80, 0xB8]);
    }

    fn ctrl(c: u8) {
        let k = code(c);
        scancodes(&[0x1D, k, k | 0x80, 0x9D]);
    }

    /// Steps the desktop until `done` (about 3 s at most).
    fn until(wm: &mut Manager, what: &str, mut done: impl FnMut(&mut Manager) -> bool) {
        for _ in 0..300 {
            wm.step();
            if done(wm) {
                return;
            }
            pit::sleep_ms(10);
        }
        panic!("timed out waiting: {what}");
    }

    fn rows_with(slot: usize, text: &str) -> usize {
        (0..60).filter(|&row| console::row_text(slot, row).is_some_and(|r| r.contains(text))).count()
    }

    /// The focused window's task slot and name.
    fn focused(wm: &Manager) -> Option<(usize, String)> {
        let w = wm.desk.focused_window()?;
        Some((w.slot, task::name_of(w.slot)))
    }

    /// True if the viewer's layer shows its picture: the pixel at the middle of the picture area
    /// (a corner between swatches of colors.bmp, never the editor's background) differs from the
    /// background of the blank cell at the top left.
    fn picture_in_layer(slot: usize) -> bool {
        let Some((w, h)) = console::surface_size(slot) else { return false };
        let (mut middle, mut back) = ([0u32; 1], [0u32; 1]);
        let ch = console::cell_px().1;
        console::copy_pixels(slot, w / 2, (h - ch) / 2, &mut middle) == 1 && console::copy_pixels(slot, 1, 1, &mut back) == 1 && middle != back
    }

    /// Waits for a focused window other than task `not`'s (the terminal, which is named after
    /// the command it runs) whose task is called `name`; returns its slot.
    fn window_named(wm: &mut Manager, name: &str, not: usize) -> usize {
        until(wm, name, |wm| focused(wm).is_some_and(|(slot, n)| n == name && slot != not));
        focused(wm).unwrap().0
    }

    /// Closes the focused window with Alt+Q and waits until `count` windows are left.
    fn close_focused(wm: &mut Manager, count: usize) {
        alt(b'q');
        until(wm, "the window closed", |wm| wm.desk.windows.len() == count);
    }

    /// Typed in a terminal window, `edit`, `gview`, `paint` and `start <folder>` open windows of
    /// their own and the prompt comes back at once; `view` stays in the terminal. The Start
    /// menu's launches open an untitled editor (Save as, replace) and Files windows.
    pub fn apps_in_windows() {
        const NAME: &str = "/st-win.txt";
        let _ = fs::with(|fs| fs.remove(NAME, false));
        let mut wm = Manager::start().expect("the windowed desktop starts");
        alt(b't');
        until(&mut wm, "a terminal window", |wm| wm.desk.focused.is_some());
        let term = focused(&wm).unwrap().0;
        until(&mut wm, "the prompt", |_| rows_with(term, "/>") == 1);

        // edit: its own window, the prompt is back in the terminal at once.
        type_text("edit /st-win.txt\n");
        let editor = window_named(&mut wm, "st-win.txt", term);
        assert_ne!(editor, term);
        assert_eq!(wm.desk.windows.len(), 2);
        until(&mut wm, "the prompt back", |_| rows_with(term, "/>") == 2);
        until(&mut wm, "the editor's status bar", |_| rows_with(editor, "st-win.txt") == 1);
        type_text("abc");
        ctrl(b's');
        until(&mut wm, "the file saved", |_| fs::with(|fs| fs.read(NAME)).is_ok_and(|d| d == b"abc\n"));
        close_focused(&mut wm, 1);
        assert_eq!(focused(&wm).map(|f| f.0), Some(term), "the terminal has the keyboard again");

        // gview and paint: windows of their own, with their character forms.
        type_text("gview /pictures/colors.bmp\n");
        let viewer = window_named(&mut wm, "colors.bmp", term);
        until(&mut wm, "the viewer's status bar", |_| rows_with(viewer, "colors.bmp") == 1);
        until(&mut wm, "the viewer's pixel layer", |_| console::has_surface(viewer));
        let (cols, rows) = console::screen_size(viewer).expect("the viewer's screen");
        let cell = console::cell_px();
        assert_eq!(console::surface_size(viewer), Some((cols * cell.0, rows * cell.1)), "the layer is the window's grid in pixels");
        assert_eq!(rows_with(viewer, "text mode"), 0, "no text-mode note in a window");
        until(&mut wm, "the prompt back", |_| rows_with(term, "/>") == 3);

        // A theme change with the viewer open: it sees the new generation before the desktop has
        // made the layers again, and draws its picture into the layer that is about to go. The
        // new layer must get the picture too (the desktop is not stepped for a while, so the
        // viewer is certain to draw first).
        until(&mut wm, "the picture in the layer", |_| picture_in_layer(viewer));
        crate::theme::apply(crate::theme::current());
        for _ in 0..30 {
            pit::sleep_ms(10);
        }
        until(&mut wm, "the picture in the new layer", |_| picture_in_layer(viewer));
        close_focused(&mut wm, 1);
        type_text("paint\n");
        let painter = window_named(&mut wm, "paint", term);
        until(&mut wm, "paint's pixel layer", |_| console::has_surface(painter));
        until(&mut wm, "the prompt back", |_| rows_with(term, "/>") == 4);
        close_focused(&mut wm, 1);

        // view stays inside the terminal's window.
        type_text("view /pictures/colors.bmp\n");
        until(&mut wm, "view running in the terminal", |_| task::name_of(term).starts_with("view"));
        for _ in 0..10 {
            wm.step();
            pit::sleep_ms(10);
        }
        assert_eq!(wm.desk.windows.len(), 1, "view opened no window");
        type_text("q");
        until(&mut wm, "view ended", |_| task::name_of(term) == "Terminal");

        // start on a folder: a Files window, which browses in place; Ctrl-Q closes it.
        type_text("start /pictures\n");
        let files = window_named(&mut wm, "/pictures - Files", term);
        until(&mut wm, "the Files list", |_| rows_with(files, "wallpapers") == 1 && rows_with(files, "colors.bmp") == 1);
        until(&mut wm, "the Files window's own size", |_| console::screen_size(files) == Some(FILES_GRID));
        until(&mut wm, "the Files window's icon layer", |_| console::has_surface(files));
        scancodes(&[0x0E, 0x8E]); // Backspace: the folder above
        until(&mut wm, "the folder above", |_| task::name_of(files) == "/ - Files");
        until(&mut wm, "the list of /", |_| rows_with(files, "programs") == 1);
        ctrl(b'q');
        until(&mut wm, "the Files window closed", |wm| wm.desk.windows.len() == 1);

        // The Start menu's Text Editor: untitled; the first save asks for a name, an existing
        // one asks first; the window takes the file's name.
        let slot = launch(Launch::TextEditor(None)).ok().expect("an untitled editor");
        assert_eq!(window_named(&mut wm, "Untitled", term), slot);
        type_text("xy");
        ctrl(b's');
        until(&mut wm, "Save as", |_| rows_with(slot, "Save as:") == 1);
        type_text("/st-win.txt\n");
        until(&mut wm, "replace?", |_| rows_with(slot, "replace? (y/n)") == 1);
        type_text("y");
        until(&mut wm, "the file replaced", |_| fs::with(|fs| fs.read(NAME)).is_ok_and(|d| d == b"xy\n"));
        until(&mut wm, "the title follows the file", |wm| focused(wm).is_some_and(|(_, n)| n == "st-win.txt"));
        close_focused(&mut wm, 1);

        // Files from the Start menu (Documents is /desktop); errors are one line.
        launch(Launch::Files(String::from("/desktop"))).ok().expect("a Files window");
        let files = window_named(&mut wm, "/desktop - Files", term);
        until(&mut wm, "the Files window's own size", |_| console::screen_size(files) == Some(FILES_GRID));
        close_focused(&mut wm, 1);
        assert!(launch(Launch::Files(String::from(NAME))).is_err(), "a file is not a folder");
        assert!(launch(Launch::Open(String::from("/no-such-file"))).is_err());

        wm.leave();
        assert!(task::list().iter().all(|t| t.slot == task::BOOT), "every window's task ended");
        fs::with(|fs| fs.remove(NAME, false)).unwrap();
    }

    /// The pixels of row `y` of a window's layer.
    fn layer_row(slot: usize, y: usize) -> alloc::vec::Vec<u32> {
        let Some((w, _)) = console::surface_size(slot) else { return alloc::vec::Vec::new() };
        let mut row = alloc::vec![0u32; w];
        let n = console::copy_pixels(slot, 0, y, &mut row);
        row.truncate(n);
        row
    }

    /// The pixels of a viewport row sample: a sum over rows through the middle.
    fn picture_sum(slot: usize) -> u64 {
        let Some((_, h)) = console::surface_size(slot) else { return 0 };
        (0..9).flat_map(|k| layer_row(slot, h / 2 + k * 8 - 32)).map(|p| p as u64).sum()
    }

    /// The 3D Demo on the real desktop: `3d` and the Start menu's launch open a window of
    /// the right size that draws and spins, keys and scenes reach it, two demos and paint draw
    /// side by side, closing frees what they took, and `3d torus` opens the torus.
    pub fn demo_windows() {
        use crate::demo3d::{self, Scene};
        let mut wm = Manager::start().expect("the windowed desktop starts");
        alt(b't');
        until(&mut wm, "a terminal window", |wm| wm.desk.focused.is_some());
        let term = focused(&wm).unwrap().0;
        until(&mut wm, "the prompt", |_| rows_with(term, "/>") == 1);
        let used_before = crate::heap::stats().used;

        // `3d` in a terminal: its own window, the prompt is back at once
        type_text("3d
");
        let cube = window_named(&mut wm, demo3d::TITLE, term);
        until(&mut wm, "the prompt back", |_| rows_with(term, "/>") == 2);
        until(&mut wm, "the window's own size", |_| console::screen_size(cube) == Some(demo3d::GRID));
        until(&mut wm, "the pixel layer", |_| console::has_surface(cube));
        let cell = console::cell_px();
        assert_eq!(console::surface_size(cube), Some((demo3d::GRID.0 * cell.0, demo3d::GRID.1 * cell.1)));
        let (w, h) = console::surface_size(cube).unwrap();
        let bg = demo3d::Colors::current().bg;
        // the cube is in the middle of the viewport, the background around it
        until(&mut wm, "the cube drawn", |_| layer_row(cube, h / 2).iter().any(|&p| p != bg) && layer_row(cube, 2).first() == Some(&bg));
        let row = layer_row(cube, h / 2);
        assert_eq!(row.len(), w);
        assert_eq!((row[2], row[w - 3]), (bg, bg), "the background at the sides");
        // it spins: the picture changes by itself
        let first = picture_sum(cube);
        until(&mut wm, "the picture changing", |_| picture_sum(cube) != first);
        // the status row shows the numbers, and the keys reach the window
        until(&mut wm, "the status row", |_| rows_with(cube, "tris") == 1 && rows_with(cube, "flat") == 1);
        type_text("w");
        until(&mut wm, "wireframe", |_| rows_with(cube, "wireframe") == 1);
        type_text("w");
        type_text("r");
        until(&mut wm, "half resolution", |_| rows_with(cube, "half resolution") == 1);
        type_text("r");
        until(&mut wm, "full size", |_| rows_with(cube, "half resolution") == 0 && rows_with(cube, "320x240") == 0);
        type_text("3");
        until(&mut wm, "smooth torus", |_| rows_with(cube, "smooth") == 1);
        type_text(" ");
        until(&mut wm, "paused", |_| rows_with(cube, "paused") == 1);

        // a second demo (the Start menu's launch, on the sphere) and paint: all draw
        let sphere = launch(Launch::Demo3d(Scene::Sphere)).ok().expect("a second demo");
        assert_eq!(window_named(&mut wm, demo3d::TITLE, term), sphere);
        until(&mut wm, "the sphere drawn", |_| console::has_surface(sphere) && layer_row(sphere, h / 2).iter().any(|&p| p != bg));
        let painter = launch(Launch::Paint(None)).ok().expect("paint");
        until(&mut wm, "paint's layer", |_| console::has_surface(painter));
        let a = picture_sum(sphere);
        until(&mut wm, "the sphere going on", |_| picture_sum(sphere) != a);
        until(&mut wm, "paint's canvas", |_| picture_sum(painter) != 0);
        // the paused demo does not change
        let frozen = picture_sum(cube);
        for _ in 0..30 {
            wm.step();
            pit::sleep_ms(10);
        }
        assert_eq!(picture_sum(cube), frozen, "paused");

        // closing the three frees what they took (to within 64 KiB)
        close_focused(&mut wm, 3);
        close_focused(&mut wm, 2);
        let win = wm.desk.windows.iter().find(|w| w.slot == cube).map(|w| w.id).expect("the first demo's window");
        wm.desk.focus(Some(win));
        close_focused(&mut wm, 1);
        for _ in 0..20 {
            wm.step();
            pit::sleep_ms(10);
        }
        crate::task::reap();
        let used_after = crate::heap::stats().used;
        let drift = used_after.abs_diff(used_before);
        assert!(drift < 64 * 1024, "the heap changed by {drift} bytes after closing the demos and paint");
        assert_eq!(focused(&wm).map(|f| f.0), Some(term));

        // `3d torus` and a bad name, typed in the terminal
        type_text("3d torus
");
        let torus = window_named(&mut wm, demo3d::TITLE, term);
        until(&mut wm, "the torus", |_| rows_with(torus, "smooth") == 1);
        close_focused(&mut wm, 1);
        type_text("3d cone
");
        until(&mut wm, "the error", |_| rows_with(term, "not a scene") == 1);
        wm.leave();
        assert!(task::list().iter().all(|t| t.slot == task::BOOT), "every window's task ended");
    }
}

#[cfg(feature = "qemu-test")]
pub use live::{apps_in_windows, demo_windows};

fn entry(name: &str, kind: FileType, size: u32) -> Entry {
    Entry { name: String::from(name), kind, size }
}

fn press(f: &mut Files, row: usize, col: usize, button: Button, now: u64) -> Act {
    let event = mouse::Event { action: mouse::Action::Down(button), x: (col * 8 + 3) as u16, y: (row * 16 + 5) as u16, dx: 0, dy: 0, buttons: button.bit() };
    f.mouse(event, (8, 16), now)
}

fn window(entries: Vec<Entry>) -> Files {
    let mut f = Files::new();
    f.set_size(80, 24);
    f.set_folder("/docs", entries, None);
    f
}

fn text(cells: &[u16]) -> String {
    cells.iter().map(|&c| (c & 0xFF) as u8 as char).collect()
}

/// The Files window's list model: labels, columns, the scroll thumb, what every key asks for,
/// the questions on the status row, the mouse, and the text of the rows.
pub fn files_model() {
    assert_eq!((files::size_text(0), files::size_text(1023), files::size_text(2048)), ("0 B".into(), "1023 B".into(), "2 KiB".into()));
    assert_eq!(files::size_text(1024 * 1024 + 104_000), "1.0 MiB");
    assert_eq!(files::size_text(5 * 1024 * 1024 * 1024 / 2), "2.5 GiB");
    assert_eq!((files::type_label(FileType::Dir), files::type_label(FileType::Image), files::type_label(FileType::Exe)), ("Folder", "Picture", "Program"));
    // 80 columns: Name, Type at 58, Size at 69, the scroll column at 79; narrower drops columns
    assert_eq!(files::columns(80), (57, Some(58), Some(69)));
    assert_eq!(files::columns(40), (28, None, Some(29)));
    assert_eq!(files::columns(20), (19, None, None));
    assert_eq!(files::thumb(10, 0, 20, 18), (0, 18), "everything shows: the thumb fills the track");
    assert_eq!(files::thumb(100, 0, 20, 18), (0, 3));
    assert_eq!(files::thumb(100, 80, 20, 18), (15, 3), "scrolled to the end: the thumb is at the bottom");

    let list = || {
        vec![
            entry("docs", FileType::Dir, 0),
            entry("pictures", FileType::Dir, 0),
            entry("a.txt", FileType::Text, 300),
            entry("b.bmp", FileType::Image, 2048),
            entry("prog.vex", FileType::Exe, 90),
        ]
    };
    let mut f = window(list());
    assert_eq!(f.visible(), 21);
    // moving
    f.handle(Key::Down);
    assert_eq!(f.sel, 1);
    f.handle(Key::End);
    assert_eq!(f.sel, 4);
    f.handle(Key::Down);
    assert_eq!(f.sel, 4, "no further than the last");
    f.handle(Key::Home);
    assert_eq!(f.sel, 0);
    f.handle(Key::PageDown);
    assert_eq!(f.sel, 4);
    f.handle(Key::PageUp);
    assert_eq!(f.sel, 0);
    // a letter jumps to the next name that starts with it
    f.handle(Key::Char(b'B'));
    assert_eq!(f.sel, 3);
    f.handle(Key::Char(b'z'));
    assert_eq!(f.sel, 3, "no such name: stays");
    // opening
    f.handle(Key::Home);
    assert_eq!(f.handle(Key::Enter), Act::Enter("/docs/docs".into()));
    f.handle(Key::Down);
    f.handle(Key::Down);
    assert_eq!(f.handle(Key::Enter), Act::Open("/docs/a.txt".into()));
    assert_eq!(f.handle(Key::Backspace), Act::Enter("/".into()), "Backspace: the parent folder");
    let root = Files::new();
    assert!(root.back.is_empty() && root.selected().is_none());
    let mut at_root = window(list());
    at_root.cwd = "/".into();
    assert_eq!(at_root.handle(Key::Backspace), Act::None, "the root has no parent");
    // Back
    assert_eq!(f.handle(Key::Combo { key: Named::Left, mods: MOD_ALT }), Act::None, "nothing to go back to");
    f.back.push(("/pictures".into(), "b.bmp".into()));
    assert_eq!(f.handle(Key::Combo { key: Named::Left, mods: MOD_ALT }), Act::Back("/pictures".into(), "b.bmp".into()));
    assert!(f.back.is_empty());
    // editing, painting, the wallpaper
    f.handle(Key::Home);
    assert_eq!(f.handle(Key::Char(b'e')), Act::None, "a folder is not edited");
    assert_eq!(f.handle(Key::Char(b't')), Act::None);
    f.handle(Key::Down);
    f.handle(Key::Down);
    assert_eq!(f.handle(Key::Char(b'e')), Act::Edit("/docs/a.txt".into()));
    assert_eq!(f.handle(Key::Char(b'h')), Act::EditHex("/docs/a.txt".into()));
    assert_eq!(f.handle(Key::Char(b't')), Act::EditText("/docs/a.txt".into()));
    assert_eq!(f.handle(Key::Char(b'w')), Act::None, "only a picture is a wallpaper");
    assert_eq!(f.handle(Key::Char(b'p')), Act::Paint(None), "paint on a blank canvas for a text file");
    f.handle(Key::Down);
    assert_eq!(f.handle(Key::Char(b'p')), Act::Paint(Some("/docs/b.bmp".into())));
    assert_eq!(f.handle(Key::Char(b'w')), Act::Wallpaper("/docs/b.bmp".into()));
    assert_eq!(f.handle(Key::Char(b'c')), Act::Menu(None));
    assert_eq!(f.handle(Key::Combo { key: Named::Menu, mods: 0 }), Act::Menu(None));
    assert_eq!(f.handle(Key::Combo { key: Named::F(10), mods: MOD_SHIFT }), Act::Menu(None));
    assert_eq!(f.handle(Key::Char(b'r')), Act::Refresh);
    assert_eq!(f.handle(Key::Ctrl(b'q')), Act::Close);
    assert_eq!(f.handle(Key::Close), Act::Close);

    // rename: asks on the status row, takes characters and Backspace, Esc and the same name
    // change nothing
    assert_eq!(f.handle(Key::Char(b'n')), Act::None);
    assert_eq!(f.prompt, Some(Prompt::Rename { from: "b.bmp".into(), text: "b.bmp".into() }));
    let (left, _) = f.status();
    assert!(left.starts_with("Rename to: b.bmp"), "{left}");
    f.handle(Key::Backspace);
    f.handle(Key::Backspace);
    f.handle(Key::Backspace);
    f.handle(Key::Backspace);
    f.handle(Key::Char(b'.'));
    f.handle(Key::Char(b'x'));
    assert_eq!(f.handle(Key::Enter), Act::Rename("/docs/b.bmp".into(), "/docs/b.x".into()));
    assert!(f.prompt.is_none());
    f.handle(Key::Char(b'n'));
    assert_eq!(f.handle(Key::Enter), Act::None, "the same name: nothing to do");
    f.handle(Key::Char(b'n'));
    assert_eq!(f.handle(Key::Escape), Act::None);
    assert!(f.prompt.is_none());
    // a new folder
    f.handle(Key::Char(b'k'));
    assert_eq!(f.prompt, Some(Prompt::NewFolder { text: String::new() }));
    assert_eq!(f.handle(Key::Enter), Act::None, "no name: nothing");
    f.handle(Key::Char(b'k'));
    for b in *b"new" {
        f.handle(Key::Char(b));
    }
    assert_eq!(f.handle(Key::Enter), Act::Mkdir("/docs/new".into()));
    // delete: y does it, n and Esc do not, other keys keep asking
    f.handle(Key::Delete);
    assert_eq!(f.prompt, Some(Prompt::Delete { name: "b.bmp".into(), dir: false, boot: false }));
    assert_eq!(f.handle(Key::Char(b'x')), Act::None);
    assert!(f.prompt.is_some(), "another key leaves the question open");
    assert_eq!(f.handle(Key::Char(b'n')), Act::None);
    assert!(f.prompt.is_none());
    f.handle(Key::Delete);
    assert_eq!(f.handle(Key::Char(b'y')), Act::Delete("/docs/b.bmp".into()));
    f.handle(Key::Home);
    f.handle(Key::Delete);
    assert_eq!(f.prompt, Some(Prompt::Delete { name: "docs".into(), dir: true, boot: false }));
    assert!(f.status().0.contains("and everything in it"));
    f.handle(Key::Escape);
    let mut sys = Files::new();
    sys.set_size(80, 24);
    sys.set_folder("/system", vec![entry("kernel.sys", FileType::Kernel, 1000)], None);
    sys.handle(Key::Delete);
    assert!(matches!(sys.prompt, Some(Prompt::Delete { boot: true, .. })), "the kernel file warns");

    // the mouse: the path bar, rows, the scroll column
    let f2 = window(list());
    assert_eq!(f2.hit(0, 2), Hit::Back);
    assert_eq!(f2.hit(0, 12), Hit::Up);
    assert_eq!(f2.hit(0, 40), Hit::Nothing);
    assert_eq!(f2.hit(1, 5), Hit::Nothing, "the header");
    assert_eq!(f2.hit(2, 5), Hit::Row(0));
    assert_eq!(f2.hit(6, 5), Hit::Row(4));
    assert_eq!(f2.hit(7, 5), Hit::Nothing, "below the last entry");
    assert_eq!(f2.hit(23, 5), Hit::Nothing, "the status row");
    assert_eq!(f2.hit(2, 79), Hit::ScrollUp);
    assert_eq!(f2.hit(22, 79), Hit::ScrollDown);
    assert_eq!(f2.hit(10, 79), Hit::Nothing, "the thumb fills the track when everything shows");
    let mut f3 = window(list());
    assert_eq!(press(&mut f3, 4, 10, Button::Left, 100), Act::None);
    assert_eq!(f3.sel, 2, "a click chooses");
    assert_eq!(press(&mut f3, 4, 10, Button::Left, 110), Act::Open("/docs/a.txt".into()), "a double click opens");
    assert_eq!(press(&mut f3, 4, 10, Button::Left, 1000), Act::None, "a slow second click does not");
    assert_eq!(press(&mut f3, 3, 10, Button::Right, 1010), Act::Menu(Some((3, 10))));
    assert_eq!(f3.sel, 1, "a right click chooses too");
    assert_eq!(press(&mut f3, 12, 10, Button::Right, 1020), Act::None, "no menu on empty space");
    f3.back.push(("/".into(), "docs".into()));
    assert_eq!(press(&mut f3, 0, 2, Button::Left, 2000), Act::Back("/".into(), "docs".into()));
    assert_eq!(press(&mut f3, 0, 12, Button::Left, 3000), Act::Enter("/".into()));

    // many entries: the list scrolls with the chosen row, the thumb moves
    let many: Vec<Entry> = (0..100).map(|i| entry(&alloc::format!("f{i:03}"), FileType::Text, 10)).collect();
    let mut f4 = window(many);
    f4.handle(Key::End);
    assert_eq!((f4.sel, f4.top), (99, 79));
    assert_eq!(f4.hit(2 + 20, 5), Hit::Row(99));
    assert_eq!(f4.hit(5, 79), Hit::Track(-1), "above the thumb, which is at the bottom");
    assert_eq!(f4.hit(21, 79), Hit::Nothing, "on the thumb");
    f4.handle(Key::Home);
    assert_eq!((f4.sel, f4.top), (0, 0));
    assert_eq!(press(&mut f4, 15, 79, Button::Left, 10), Act::None);
    assert_eq!(f4.top, 20, "a click in the track below the thumb scrolls a page");
    assert!(f4.sel >= f4.top, "and the chosen row stays on the screen");
    f4.mouse(mouse::Event { action: mouse::Action::Wheel(-1), x: 40, y: 100, dx: 0, dy: 0, buttons: 0 }, (8, 16), 20);
    assert_eq!(f4.top, 17, "the wheel scrolls three rows");

    // the text of the rows
    let looks = Looks { bar: 0x70, content: 0x07, selected: 0x4F, dim: 0x78 };
    let mut f5 = window(list());
    f5.free = Some(5 * 1024 * 1024);
    let row = |f: &Files, r: usize| f.cells(r, &looks);
    assert!((0..24).all(|r| row(&f5, r).len() == 80));
    assert!(text(&row(&f5, 0)).starts_with("[<- Back] [^ Up] /docs"));
    assert_eq!(row(&f5, 0)[0] >> 8, 0x78, "Back is dim: nothing to go back to");
    assert_eq!(row(&f5, 0)[10] >> 8, 0x70, "Up works in /docs");
    let header = text(&row(&f5, 1));
    assert_eq!((&header[3..7], &header[58..62], &header[75..79]), ("Name", "Type", "Size"));
    let first = row(&f5, 2);
    assert_eq!((&text(&first)[3..7], &text(&first)[58..64]), ("docs", "Folder"));
    assert_eq!(first[5] >> 8, 0x4F, "the chosen row");
    assert_eq!(row(&f5, 3)[5] >> 8, 0x07);
    assert_eq!(&text(&row(&f5, 4))[74..79], "300 B");
    assert_eq!(text(&row(&f5, 2))[69..79].trim(), "", "a folder has no size");
    assert!(text(&row(&f5, 7))[..79].trim().is_empty(), "below the entries: blank");
    assert_eq!((row(&f5, 2)[79] & 0xFF, row(&f5, 22)[79] & 0xFF, row(&f5, 10)[79] & 0xFF), (0x1E, 0x1F, 0xDB));
    let status = row(&f5, 23);
    assert!(text(&status).starts_with(" 5 items"), "{}", text(&status));
    assert!(text(&status).trim_end().ends_with("Free: 5.0 MiB"));
    // a chosen name too long for its column goes on the status row
    let mut f6 = Files::new();
    f6.set_size(30, 12);
    f6.set_folder("/", vec![entry("a-very-long-file-name-indeed.txt", FileType::Text, 5)], None);
    assert!(f6.status().0.contains("a-very-long-file-name-indeed.txt"), "{}", f6.status().0);
    assert_eq!(f6.cells(2, &looks).len(), 30);
    // small windows still lay out
    for (c, r) in [(20, 6), (1, 1), (40, 12)] {
        let mut s = window(list());
        s.set_size(c, r);
        for y in 0..r {
            assert_eq!(s.cells(y, &looks).len(), c, "{c}x{r} row {y}");
        }
        let _ = (s.hit(0, 0), s.hit(r.saturating_sub(1), c.saturating_sub(1)));
    }
}

/// The Files window against the disk: making, renaming and deleting a folder, going into a
/// folder and back, a folder that cannot be read.
#[cfg(feature = "qemu-test")]
pub fn files_disk() {
    let mut f = Files::new();
    f.set_size(80, 24);
    assert!(files::load(&mut f, "/", None));
    assert!(f.entries.iter().any(|e| e.name == "docs" && e.is_dir()));
    let first_file = f.entries.iter().position(|e| !e.is_dir()).unwrap_or(f.entries.len());
    assert!(f.entries[first_file..].iter().all(|e| !e.is_dir()), "folders come first");
    let exists = |p: &str| crate::fs::with(|fs| fs.stat(p)).is_ok();

    assert!(!files::apply(&mut f, Act::Mkdir("/ftest".into())));
    assert!(exists("/ftest"));
    assert_eq!(f.selected().map(|e| e.name.as_str()), Some("ftest"), "the new folder is chosen");
    assert!(!files::apply(&mut f, Act::Rename("/ftest".into(), "/ftest2".into())));
    assert!(!exists("/ftest") && exists("/ftest2"));
    assert_eq!(f.selected().map(|e| e.name.as_str()), Some("ftest2"));
    // renaming is `mv`: into a folder that exists moves it there
    assert!(!files::apply(&mut f, Act::Mkdir("/ftest3".into())));
    assert!(!files::apply(&mut f, Act::Rename("/ftest2".into(), "/ftest3".into())));
    assert!(exists("/ftest3/ftest2"), "moved into the folder");
    // making what exists says so
    assert!(!files::apply(&mut f, Act::Mkdir("/docs".into())));
    assert!(f.message.contains("/docs"), "{}", f.message);
    // into a folder, and Back
    assert!(!files::apply(&mut f, Act::Enter("/ftest3".into())));
    assert_eq!((f.cwd.as_str(), f.back.len()), ("/ftest3", 1));
    assert_eq!(f.entries.len(), 1);
    let (path, name) = f.back.pop().unwrap();
    assert!(!files::apply(&mut f, Act::Back(path, name)));
    assert_eq!(f.cwd, "/");
    assert!(!files::apply(&mut f, Act::Enter("/no-such-folder".into())));
    assert_eq!(f.cwd, "/", "a folder that cannot be read leaves the window where it was");
    assert!(f.message.contains("/no-such-folder"), "{}", f.message);
    // delete takes a folder and what is in it
    assert!(!files::apply(&mut f, Act::Delete("/ftest3".into())));
    assert!(!exists("/ftest3") && !exists("/ftest3/ftest2"));
    assert!(!f.entries.iter().any(|e| e.name == "ftest3"));
}

/// The Task Manager's table: columns that go when narrow, keys, the questions, the mouse, the
/// text of its rows and what `sample` lists.
pub fn task_manager() {
    use super::taskmgr::{self, Act, Manager, Row, Sampler, Summary};
    let row = |id: u32, name: &str, background: bool, protected: bool| Row {
        id,
        slot: id as usize + 1,
        name: String::from(name),
        background,
        state: String::from("waiting"),
        desk: (!background).then_some(1),
        cpu: 12,
        memory: if background { String::from("16 MiB") } else { String::from("-") },
        ticks: 7 * 3600 * 100 + 5,
        protected,
    };
    let summary = Summary { free_mib: 41, total_mib: 512, uptime_secs: 2 * 3600 + 14 * 60 + 33, tasks: 3, background: 1 };
    assert_eq!(taskmgr::summary_line(&summary), "RAM 41 of 512 MiB free   up 2:14:33   3 tasks (1 background)");
    assert_eq!(taskmgr::summary_line(&Summary { tasks: 1, background: 0, ..summary }), "RAM 41 of 512 MiB free   up 2:14:33   1 task (0 background)");
    assert_eq!(taskmgr::run_time(61 * 100), "0:01:01");

    // columns: all of them at 80, then Run time, Memory, CPU and Desk go, Name stays 12 wide
    let widths = |cols: usize| {
        let (name_end, at) = taskmgr::columns(cols);
        assert!(name_end >= 6 + 12 || cols <= 50, "{cols}: the name has room");
        (at.iter().filter(|c| c.is_some()).count(), name_end)
    };
    assert_eq!(widths(80).0, 6);
    assert_eq!(widths(70).0, 5, "Run time went");
    assert_eq!(widths(60).0, 4, "and Memory");
    assert_eq!(widths(50).0, 2, "and CPU and Desk");
    assert_eq!(widths(40).0, 2);
    let (_, at) = taskmgr::columns(80);
    assert_eq!(at[5], Some((68, 10)), "Run time ends a cell before the scroll column");

    let mut m = Manager::new();
    m.set_size(80, 20);
    m.set_rows(alloc::vec![row(0, "shell", false, true), row(2, "clock", true, false), row(3, "Terminal", false, false)], summary);
    let key = |m: &mut Manager, k: Key| m.handle(k);
    assert_eq!(key(&mut m, Key::Enter), Act::Show(0));
    key(&mut m, Key::Down);
    assert_eq!(key(&mut m, Key::Char(b's')), Act::Show(2));
    assert_eq!(key(&mut m, Key::Char(b'r')), Act::Refresh);
    // Delete asks, anything but y goes back; y ends it
    assert_eq!(key(&mut m, Key::Delete), Act::None);
    assert_eq!(m.bottom(), "End task 2? (y/n)");
    assert_eq!(key(&mut m, Key::Char(b'n')), Act::None);
    assert!(m.prompt.is_none() && m.bottom().starts_with("Enter show"));
    key(&mut m, Key::Char(b'k'));
    assert_eq!(key(&mut m, Key::Enter), Act::None, "Enter is not a yes");
    key(&mut m, Key::Char(b'k'));
    assert_eq!(key(&mut m, Key::Char(b'y')), Act::End(2, false));
    key(&mut m, Key::Char(b'f'));
    assert_eq!(m.bottom(), "End task 2 at once? (y/n)");
    assert_eq!(key(&mut m, Key::Char(b'Y')), Act::End(2, true));
    // the desktop's own task cannot be ended, and says so
    key(&mut m, Key::Home);
    key(&mut m, Key::Delete);
    assert!(m.prompt.is_none() && m.bottom().contains("task 0 is the desktop"), "{}", m.bottom());
    key(&mut m, Key::Down);
    assert!(m.bottom().starts_with("Enter show"), "the next key clears the message");
    assert_eq!((key(&mut m, Key::Ctrl(b'q')), key(&mut m, Key::Close)), (Act::Close, Act::Close));
    // a new table keeps the chosen task, and drops a question about one that went
    key(&mut m, Key::End);
    key(&mut m, Key::Delete);
    assert_eq!(m.selected().map(|r| r.id), Some(3));
    m.set_rows(alloc::vec![row(0, "shell", false, true), row(3, "Terminal", false, false)], summary);
    assert_eq!((m.selected().map(|r| r.id), m.prompt.is_some()), (Some(3), true));
    m.set_rows(alloc::vec![row(0, "shell", false, true)], summary);
    assert!(m.prompt.is_none() && m.message == "that task has ended" && m.selected().map(|r| r.id) == Some(0));

    // many tasks scroll: the keys keep the chosen one on the screen, the track and wheel work
    let many: Vec<Row> = (0..40).map(|i| row(i, "task", false, i == 0)).collect();
    let mut m = Manager::new();
    m.set_size(80, 20);
    m.set_rows(many, summary);
    assert_eq!(m.visible(), 17);
    key(&mut m, Key::End);
    assert_eq!((m.sel, m.top), (39, 23));
    key(&mut m, Key::PageUp);
    assert_eq!(m.sel, 23);
    let click = |m: &mut Manager, row: usize, col: usize, now: u64| {
        let event = mouse::Event { action: mouse::Action::Down(Button::Left), x: (col * 8 + 3) as u16, y: (row * 16 + 5) as u16, dx: 0, dy: 0, buttons: 1 };
        m.mouse(event, (8, 16), now)
    };
    let top = m.top;
    assert_eq!(click(&mut m, 2 + 3, 10, 100), Act::None);
    assert_eq!(m.sel, top + 3, "a click chooses the row");
    assert_eq!(click(&mut m, 2 + 3, 10, 110), Act::Show(m.rows[top + 3].id), "a double click shows it");
    assert_eq!(click(&mut m, 2, 79, 500), Act::None);
    assert_eq!(m.top, top - 1, "the arrow in the scroll column scrolls");
    m.mouse(mouse::Event { action: mouse::Action::Wheel(-1), x: 40, y: 100, dx: 0, dy: 0, buttons: 0 }, (8, 16), 600);
    assert_eq!(m.top, top - 4, "the wheel scrolls three rows");

    // the text of the rows: every row is as wide as the window, the scroll column is last
    let looks = Looks { bar: 0x70, content: 0x07, selected: 0x4F, dim: 0x78 };
    let mut m = Manager::new();
    m.set_size(80, 20);
    m.set_rows(alloc::vec![row(0, "shell", false, true), row(12, "a-background-program-with-a-very-long-name-indeed", true, false)], summary);
    let text = |m: &Manager, r: usize| -> String { m.cells(r, &looks).iter().map(|&c| (c & 0xFF) as u8 as char).collect() };
    assert!((0..20).all(|r| m.cells(r, &looks).len() == 80));
    assert!(text(&m, 0).starts_with(" RAM 41 of 512 MiB free"));
    let header = text(&m, 1);
    for word in ["ID", "Name", "Kind", "State", "Desk", "CPU", "Memory", "Run time"] {
        assert!(header.contains(word), "{header:?} has {word}");
    }
    let first = text(&m, 2);
    assert!(first.contains("shell") && first.contains("window") && first.contains("waiting") && first.contains(" 12%") && first.contains("7:00:00"), "{first:?}");
    let second = text(&m, 3);
    assert!(second.contains("   12 a-backgroun...") && second.contains("background") && second.contains("16 MiB"), "{second:?}");
    assert_eq!(m.cells(2, &looks)[0] & 0xFF00, 0x4F00, "the chosen row is drawn selected");
    assert_eq!(m.cells(3, &looks)[0] & 0xFF00, 0x0700);
    assert_eq!((m.cells(2, &looks)[79] & 0xFF) as u8, 0x1E, "the scroll column starts with its up arrow");
    assert!(text(&m, 19).starts_with(" Enter show  Del end task"));

    // what `sample` lists: the tasks that exist, no ended one, jobs as background, this task not
    // endable; a job that ended is gone from the next table
    let mut sampler = Sampler::default();
    let (id, slot) = {
        let (slot, id) = crate::task::spawn_job("selftest listed", None, || crate::pit::sleep_ms(300)).expect("a job");
        (id, slot)
    };
    let (rows, sum) = taskmgr::sample(&mut sampler);
    let mine = rows.iter().find(|r| r.id == id).expect("the job is listed");
    assert!(mine.background && !mine.protected && mine.slot == slot && mine.name == "selftest listed");
    let boot = rows.iter().find(|r| r.slot == crate::task::BOOT).expect("the boot task");
    assert!(boot.protected && !boot.background);
    assert_eq!(sum.tasks, rows.len());
    assert_eq!(sum.background, rows.iter().filter(|r| r.background).count());
    assert!(sum.total_mib > 0 && sum.free_mib <= sum.total_mib);
    crate::selftest::wait_for("the job to end", || crate::task::slot_of(id).is_none());
    let (rows, _) = taskmgr::sample(&mut sampler);
    assert!(!rows.iter().any(|r| r.id == id), "an ended task is not shown");
    drop(crate::task::take_finished_jobs(crate::task::id_of(crate::task::BOOT)));
    crate::console::forget_outputs();
    drop(crate::task::take_job_toasts());
}
