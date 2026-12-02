//! Self-tests for opening apps in windows (`launch.rs`), the Files window and the editor's
//! `Save as:`. They run in the test build only (`selftest::test_only`); the ones that write to
//! the disk or start the windowed desktop are also compiled only there.

use super::home::{Action, Home};
use super::launch::{self, files_action};
use crate::editor::Editor;
use crate::input::Key;
use alloc::string::String;

/// Where commands open their apps, the names they get, and the Files window's actions.
pub fn launching() {
    // Outside the desktop every command runs where it was typed.
    assert!(!launch::in_window(), "no window outside the desktop");
    assert_eq!(launch::file_name("/docs/index.txt"), "index.txt");
    assert_eq!(launch::file_name("notes.txt"), "notes.txt");
    assert_eq!(launch::file_name("/"), "/");
    assert_eq!(launch::files_title("/pictures"), "/pictures - Files");

    // The Files window: folders open in the same window, Ctrl-Q closes it.
    let mut home = Home::new();
    home.files = true;
    home.load("/");
    assert_eq!(home.cwd, "/");
    assert!(!files_action(&mut home, Action::Enter(String::from("/docs"))), "a folder keeps the window");
    assert_eq!(home.cwd, "/docs");
    assert!(home.icons().iter().any(|i| i.name == "index.txt"), "the folder's files are shown");
    assert!(!files_action(&mut home, Action::Enter(String::from("/no-such-folder"))));
    assert_eq!(home.cwd, "/docs", "a folder that cannot be read leaves the window where it was");
    assert!(home.message.contains("/no-such-folder"), "and says why: {}", home.message);
    assert_eq!(home.handle(Key::Ctrl(b'q')), Action::Quit);
    assert!(files_action(&mut home, Action::Quit), "Ctrl-Q closes the window");
    assert_eq!(home.handle(Key::Backspace), Action::Enter(String::from("/")));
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
        assert_eq!(rows_with(viewer, "text mode"), 0, "no text-mode note in a window");
        until(&mut wm, "the prompt back", |_| rows_with(term, "/>") == 3);
        close_focused(&mut wm, 1);
        type_text("paint\n");
        window_named(&mut wm, "paint", term);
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
        until(&mut wm, "the Files grid", |_| rows_with(files, "FILES  /pictures") == 1);
        until(&mut wm, "the Files window's own size", |_| console::screen_size(files) == Some(FILES_GRID));
        scancodes(&[0x0E, 0x8E]); // Backspace: the folder above
        until(&mut wm, "the folder above", |_| task::name_of(files) == "/ - Files");
        until(&mut wm, "the grid of /", |_| rows_with(files, "FILES  / ") == 1);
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
}

#[cfg(feature = "qemu-test")]
pub use live::apps_in_windows;
