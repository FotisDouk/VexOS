//! The system's looks: the colors of the shell, the editors and the desktop, the RGB values of the
//! 16 colors (the palette), and a few options (the taskbar clock, the cursor).
//!
//! Saved in `/system/theme.cfg` by the `theme` command and read at boot. The file is text, one
//! setting per line, so it can also be changed in the editor. Settings it does not mention keep
//! their default values (the `vex` preset, D-021).
//!
//! The presets' chrome colours (the windowed desktop's items, the palette, the accent) come from
//! `gfx::ui::preset`, the design's table, so the host renders and the kernel draw alike;
//! `Theme::look` resolves a theme for `gfx::ui`.

use crate::display::{self, CursorShape};
use gfx::ui::preset::{Items, Preset};
use gfx::ui::IconColor;
pub use gfx::ui::wallpaper::Mode as WallpaperMode;
use crate::fs;
use crate::sync::SpinLock;
use crate::vga::{self, Color};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use Color::*;

pub const CONFIG_PATH: &str = "/system/theme.cfg";

/// Everything that has colors of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Shell,
    Editor,
    EditorStatus,
    EditorDim,
    Desktop,
    DesktopHeader,
    DesktopHint,
    DesktopMessage,
    DesktopSelected,
    DesktopFrame,
    IconTerminal,
    IconFiles,
    IconUp,
    IconDir,
    IconText,
    IconAsm,
    IconVex,
    IconScript,
    IconSys,
    IconBoot,
    IconRaw,
    IconImage,
    IconPaint,
    Taskbar,
    TaskbarActive,
    TaskbarClock,
    Switcher,
    SwitcherSelected,
    Window,
    WindowActive,
    WindowInactive,
    WindowBorder,
    Content,
    ContentSelected,
    ContentDim,
    Menu,
    MenuSelected,
    MenuDim,
    ButtonClose,
    IconEditor,
    IconHex,
    Icon3d,
    IconModel,
    IconTasks,
}

/// A setting's name, whether it has a background color of its own (a "pair") or uses the one of
/// `base`, and what it colors.
pub struct ItemInfo {
    pub item: Item,
    pub name: &'static str,
    /// The item whose background a foreground-only item is drawn on.
    pub base: Option<Item>,
    pub about: &'static str,
}

const fn pair(item: Item, name: &'static str, about: &'static str) -> ItemInfo {
    ItemInfo { item, name, base: None, about }
}

const fn on(item: Item, name: &'static str, base: Item, about: &'static str) -> ItemInfo {
    ItemInfo { item, name, base: Some(base), about }
}

/// In the order of `Item`.
pub const ITEMS: &[ItemInfo] = &[
    pair(Item::Shell, "shell", "terminals and the shell"),
    pair(Item::Editor, "editor", "text of the text and hex editors"),
    pair(Item::EditorStatus, "editor.status", "the editors' status bar"),
    on(Item::EditorDim, "editor.dim", Item::Editor, "the ~ past the end"),
    pair(Item::Desktop, "desktop", "the home screen; icon names"),
    pair(Item::DesktopHeader, "desktop.header", "the top row"),
    pair(Item::DesktopHint, "desktop.hint", "the row of key reminders"),
    pair(Item::DesktopMessage, "desktop.message", "messages and questions"),
    pair(Item::DesktopSelected, "desktop.selected", "the chosen icon's name"),
    on(Item::DesktopFrame, "desktop.frame", Item::Desktop, "the chosen icon's box"),
    on(Item::IconTerminal, "icon.terminal", Item::Desktop, "Terminal"),
    on(Item::IconFiles, "icon.files", Item::Desktop, "Files"),
    on(Item::IconUp, "icon.up", Item::Desktop, ".. (the folder above)"),
    on(Item::IconDir, "icon.dir", Item::Desktop, "folders"),
    on(Item::IconText, "icon.text", Item::Desktop, "text files"),
    on(Item::IconAsm, "icon.asm", Item::Desktop, ".asm files"),
    on(Item::IconVex, "icon.vex", Item::Desktop, ".vex programs"),
    on(Item::IconScript, "icon.script", Item::Desktop, ".v scripts"),
    on(Item::IconSys, "icon.sys", Item::Desktop, ".sys files"),
    on(Item::IconBoot, "icon.boot", Item::Desktop, ".boot files"),
    on(Item::IconRaw, "icon.raw", Item::Desktop, ".raw files"),
    on(Item::IconImage, "icon.image", Item::Desktop, "picture files (.bmp)"),
    on(Item::IconPaint, "icon.paint", Item::Desktop, "Paint"),
    pair(Item::Taskbar, "taskbar", "the taskbar"),
    pair(Item::TaskbarActive, "taskbar.active", "the task in front"),
    pair(Item::TaskbarClock, "taskbar.clock", "the clock"),
    pair(Item::Switcher, "switcher", "the Alt+Tab list"),
    pair(Item::SwitcherSelected, "switcher.selected", "its highlighted entry"),
    pair(Item::Window, "window", "window frames, dialogs, buttons"),
    pair(Item::WindowActive, "window.active", "the focused window's title bar"),
    pair(Item::WindowInactive, "window.inactive", "other title bars"),
    on(Item::WindowBorder, "window.border", Item::Window, "outlines of windows and menus"),
    pair(Item::Content, "content", "text fields and lists"),
    pair(Item::ContentSelected, "content.selected", "the chosen list row"),
    on(Item::ContentDim, "content.dim", Item::Content, "hints in content"),
    pair(Item::Menu, "menu", "menus and the Start menu"),
    pair(Item::MenuSelected, "menu.selected", "the chosen menu row"),
    on(Item::MenuDim, "menu.dim", Item::Menu, "disabled rows, key hints"),
    pair(Item::ButtonClose, "button.close", "the close button under the pointer"),
    on(Item::IconEditor, "icon.editor", Item::Desktop, "Text Editor"),
    on(Item::IconHex, "icon.hex", Item::Desktop, "Hex Editor"),
    on(Item::Icon3d, "icon.3d", Item::Desktop, "3D Demo"),
    on(Item::IconModel, "icon.model", Item::Desktop, "Model Viewer, .obj files"),
    on(Item::IconTasks, "icon.tasks", Item::Desktop, "Task Manager"),
];

const COUNT: usize = 44;
const _: () = assert!(ITEMS.len() == COUNT);

/// The options that are not colors: name, the values it takes, and what it does.
pub const OPTIONS: &[(&str, &str, &str)] = &[
    ("clock", "24h 12h", "how the taskbar shows the time"),
    ("clock.seconds", "off on", "the taskbar clock shows seconds"),
    ("clock.date", "on off", "the taskbar shows the date"),
    ("cursor", "underline block", "the shape of the cursor"),
    ("accent", "#rrggbb", "the one accent colour (focus ring, Start mark)"),
    ("wallpaper", "none eye <file.bmp>", "the windowed desktop's picture (none: black)"),
    ("wallpaper.mode", "fill fit center tile", "how the picture covers the screen"),
    ("eye.sclera", "#rrggbb", "the eye wallpaper: the white of the eye"),
    ("eye.vein", "#rrggbb", "the eye wallpaper: its glow, sparks and outlines"),
    ("eye.iris", "#rrggbb", "the eye wallpaper: the middle of the iris"),
    ("eye.ring", "#rrggbb", "the eye wallpaper: the iris's edge, lids and shadows"),
    ("eye.pupil", "#rrggbb", "the eye wallpaper: the V in the iris"),
    ("effects", "all windows off", "3D desktop effects: all, window animations only, or none"),
];

/// The names after `eye.`, in the order of `Theme::eye`.
const EYE_NAMES: [&str; 5] = ["sclera", "vein", "iris", "ring", "pupil"];

/// The eye's colours in each preset: sclera, vein, iris, ring, pupil.
const EYE_VEX: [[u8; 3]; 5] = [[0xF6, 0xEE, 0xFF], [0xE0, 0x3C, 0xD8], [0xC4, 0x9A, 0xFF], [0x5A, 0x1E, 0xC8], [0x05, 0x03, 0x0C]];

const EYE_CLASSIC: [[u8; 3]; 5] = [[0xF0, 0xF0, 0xF0], [0xC0, 0x30, 0x30], [0x3A, 0x78, 0xE0], [0x1A, 0x3A, 0x80], [0x00, 0x00, 0x00]];

fn eye_for(p: Preset) -> [[u8; 3]; 5] {
    match p {
        Preset::Vex => EYE_VEX,
        Preset::Classic => EYE_CLASSIC,
        Preset::Dark => [[0xC8, 0xC8, 0xC8], [0x90, 0x28, 0x28], [0x50, 0xA8, 0xA8], [0x20, 0x60, 0x60], [0x00, 0x00, 0x00]],
        Preset::Light => [[0xFF, 0xFF, 0xFF], [0xD0, 0x50, 0x50], [0x2E, 0x8B, 0x57], [0x1B, 0x5E, 0x3A], [0x10, 0x10, 0x10]],
        Preset::Amber => [[0xFF, 0xD2, 0x7A], [0xA0, 0x5A, 0x00], [0xFF, 0xB0, 0x00], [0x8A, 0x4B, 0x00], [0x00, 0x00, 0x00]],
        Preset::Vga => [[0xFF, 0xFF, 0xFF], [0xAA, 0x00, 0x00], [0xFF, 0x30, 0x30], [0x80, 0x00, 0x00], [0x00, 0x00, 0x00]],
    }
}

/// The own byte of a text-colour-only item that follows its base (`content.dim`, `menu.dim`):
/// the colour is worked out from the base pair (`derived`).
const DERIVED: u8 = 0xF0;

/// Items that may be `derived`.
const DERIVABLE: [Item; 2] = [Item::ContentDim, Item::MenuDim];

/// The longest wallpaper path `theme` keeps (the shell's lines are at most 256 characters).
pub const WALLPAPER_PATH_MAX: usize = 200;

/// What the windowed desktop shows behind everything (D-019).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wallpaper {
    /// Plain black (the palette's black): the default in every preset.
    None,
    /// The eye: text-art that follows the pointer (`gfx::ui::eye`), coloured by the `eye.*`
    /// settings.
    Eye,
    /// A picture: its absolute path (kept inline so a `Theme` stays `Copy`).
    Picture { len: u8, path: [u8; WALLPAPER_PATH_MAX] },
}

impl Wallpaper {
    /// The picture at `path` (absolute, at most `WALLPAPER_PATH_MAX` bytes).
    pub fn picture(path: &str) -> Option<Wallpaper> {
        if path.is_empty() || path.len() > WALLPAPER_PATH_MAX {
            return None;
        }
        let mut bytes = [0u8; WALLPAPER_PATH_MAX];
        bytes[..path.len()].copy_from_slice(path.as_bytes());
        Some(Wallpaper::Picture { len: path.len() as u8, path: bytes })
    }

    /// The picture's path, if there is one.
    pub fn path(&self) -> Option<&str> {
        match self {
            Wallpaper::None | Wallpaper::Eye => None,
            Wallpaper::Picture { len, path } => core::str::from_utf8(&path[..*len as usize]).ok(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Theme {
    /// The color byte of every item; foreground-only items use the low 4 bits.
    colors: [u8; COUNT],
    pub palette: [[u8; 3]; 16],
    pub clock_12h: bool,
    pub clock_seconds: bool,
    pub clock_date: bool,
    pub cursor: CursorShape,
    /// The accent colour as red, green and blue.
    pub accent: [u8; 3],
    pub wallpaper: Wallpaper,
    pub wallpaper_mode: WallpaperMode,
    pub effects: crate::wm::effects::Level,
    /// The eye wallpaper's colours: sclera, vein, iris, ring, pupil.
    pub eye: [[u8; 3]; 5],
}

impl Theme {
    /// The looks a new system starts with, and a `theme.cfg` fills in (D-021): `vex`.
    pub const DEFAULT: Theme = Theme::VEX;

    /// Vexar's black and purple (D-021): near-black and dark grey chrome in vexar.gr's greys,
    /// the site's purple for title bars and selections, its light purple as the accent; light
    /// gray on black in terminals, a black text desktop. The same as `preset("vex")` (a self-test
    /// checks).
    pub const VEX: Theme = Theme {
        colors: [
            vga::attr(LightGray, Black),
            vga::attr(LightGray, Black),
            vga::attr(LightGray, DarkGray),
            Magenta as u8,
            vga::attr(White, Black),
            vga::attr(White, Magenta),
            vga::attr(LightGray, DarkGray),
            vga::attr(Yellow, Black),
            vga::attr(White, Magenta),
            Pink as u8,
            LightGreen as u8,
            LightCyan as u8,
            LightGray as u8,
            Yellow as u8,
            LightGray as u8,
            LightCyan as u8,
            Pink as u8,
            Pink as u8,
            LightRed as u8,
            LightRed as u8,
            Brown as u8,
            Pink as u8,
            LightGreen as u8,
            vga::attr(LightGray, DarkGray),
            vga::attr(White, Magenta),
            vga::attr(White, DarkGray),
            vga::attr(LightGray, DarkGray),
            vga::attr(White, Magenta),
            vga::attr(LightGray, DarkGray),
            vga::attr(White, Magenta),
            vga::attr(LightGray, DarkGray),
            Black as u8,
            vga::attr(LightGray, Black),
            vga::attr(White, Magenta),
            DERIVED,
            vga::attr(LightGray, DarkGray),
            vga::attr(White, Magenta),
            DERIVED,
            vga::attr(White, Red),
            LightBlue as u8,
            LightRed as u8,
            LightCyan as u8,
            LightGreen as u8,
            LightBlue as u8,
        ],
        palette: rgb_palette(gfx::ui::preset::VEX_PALETTE),
        clock_12h: false,
        clock_seconds: false,
        clock_date: true,
        cursor: CursorShape::Underline,
        accent: [0xB7, 0x94, 0xFF],
        wallpaper: Wallpaper::None,
        wallpaper_mode: WallpaperMode::Fill,
        effects: crate::wm::effects::Level::All,
        eye: EYE_VEX,
    };

    /// The classic looks (D-012, D-019): a black windowed desktop, light grey chrome, navy title
    /// bars, light gray text on black in terminals, a teal text desktop. The same as
    /// `preset("classic")` (a self-test checks), and the base the other presets change.
    pub const CLASSIC: Theme = Theme {
        colors: [
            vga::attr(LightGray, Black),
            vga::attr(LightGray, Black),
            vga::attr(Black, LightGray),
            DarkGray as u8,
            vga::attr(White, Cyan),
            vga::attr(Black, Cyan),
            vga::attr(LightCyan, Blue),
            vga::attr(Yellow, Blue),
            vga::attr(White, Blue),
            LightCyan as u8,
            LightGreen as u8,
            LightCyan as u8,
            LightGray as u8,
            Yellow as u8,
            White as u8,
            LightCyan as u8,
            LightGreen as u8,
            Pink as u8,
            LightRed as u8,
            LightRed as u8,
            Brown as u8,
            Pink as u8,
            LightGreen as u8,
            vga::attr(Black, LightGray),
            vga::attr(White, Blue),
            vga::attr(Black, LightGray),
            vga::attr(Black, LightGray),
            vga::attr(White, Blue),
            vga::attr(Black, LightGray),
            vga::attr(White, Blue),
            vga::attr(White, DarkGray),
            Black as u8,
            vga::attr(Black, White),
            vga::attr(White, Blue),
            DERIVED,
            vga::attr(Black, LightGray),
            vga::attr(White, Blue),
            DERIVED,
            vga::attr(White, Red),
            LightBlue as u8,
            LightRed as u8,
            LightCyan as u8,
            LightGreen as u8,
            LightBlue as u8,
        ],
        palette: CLASSIC_PALETTE,
        clock_12h: false,
        clock_seconds: false,
        clock_date: true,
        cursor: CursorShape::Underline,
        accent: [0x3A, 0x78, 0xE0],
        wallpaper: Wallpaper::None,
        wallpaper_mode: WallpaperMode::Fill,
        effects: crate::wm::effects::Level::All,
        eye: EYE_CLASSIC,
    };

    /// The full color byte of `item` (foreground-only items get their base's background).
    pub fn attr(&self, item: Item) -> u8 {
        let info = &ITEMS[item as usize];
        let own = self.colors[item as usize];
        match info.base {
            Some(base) if own == DERIVED => self.colors[base as usize],
            Some(base) => (self.colors[base as usize] & 0xF0) | (own & 0x0F),
            None => own,
        }
    }

    /// A text-colour-only item that is `derived` (worked out from its base pair).
    pub fn is_derived(&self, item: Item) -> bool {
        ITEMS[item as usize].base.is_some() && self.colors[item as usize] == DERIVED
    }

    /// The theme for `gfx::ui`: every chrome item resolved to RGB through the palette.
    pub fn look(&self) -> gfx::ui::Look {
        let byte = |item: Item| self.attr(item);
        let pair = |item: Item| {
            let a = byte(item);
            (a & 0x0F, a >> 4)
        };
        let fg = |item: Item| byte(item) & 0x0F;
        let mut icons = [0u8; gfx::ui::ICON_COLORS];
        for (k, item) in ICON_ITEMS {
            icons[k as usize] = fg(item);
        }
        let items = Items {
            shell: pair(Item::Shell),
            desktop: pair(Item::Desktop),
            desktop_selected: pair(Item::DesktopSelected),
            desktop_frame: fg(Item::DesktopFrame),
            taskbar: pair(Item::Taskbar),
            taskbar_active: pair(Item::TaskbarActive),
            taskbar_clock: pair(Item::TaskbarClock),
            switcher: pair(Item::Switcher),
            switcher_selected: pair(Item::SwitcherSelected),
            window: pair(Item::Window),
            window_active: pair(Item::WindowActive),
            window_inactive: pair(Item::WindowInactive),
            window_border: fg(Item::WindowBorder),
            content: pair(Item::Content),
            content_selected: pair(Item::ContentSelected),
            menu: pair(Item::Menu),
            menu_selected: pair(Item::MenuSelected),
            button_close: pair(Item::ButtonClose),
            icons,
        };
        let palette: [u32; 16] = core::array::from_fn(|i| {
            let [r, g, b] = self.palette[i];
            (r as u32) << 16 | (g as u32) << 8 | b as u32
        });
        let [r, g, b] = self.accent;
        let mut look = gfx::ui::Look::from_indices(&palette, (r as u32) << 16 | (g as u32) << 8 | b as u32, &items);
        let rgb = |item: Item| palette[(byte(item) & 0x0F) as usize];
        if !self.is_derived(Item::ContentDim) {
            look.content_dim = Some(rgb(Item::ContentDim));
        }
        if !self.is_derived(Item::MenuDim) {
            look.menu_dim = Some(rgb(Item::MenuDim));
        }
        look
    }

    /// Sets the chrome items, the palette and the accent of a `gfx` preset.
    fn set_look(&mut self, p: Preset) {
        let it = p.items();
        let mut pair = |item: Item, (f, b): (u8, u8)| self.colors[item as usize] = (b & 0x0F) << 4 | (f & 0x0F);
        pair(Item::Shell, it.shell);
        pair(Item::Desktop, it.desktop);
        pair(Item::DesktopSelected, it.desktop_selected);
        pair(Item::Taskbar, it.taskbar);
        pair(Item::TaskbarActive, it.taskbar_active);
        pair(Item::TaskbarClock, it.taskbar_clock);
        pair(Item::Switcher, it.switcher);
        pair(Item::SwitcherSelected, it.switcher_selected);
        pair(Item::Window, it.window);
        pair(Item::WindowActive, it.window_active);
        pair(Item::WindowInactive, it.window_inactive);
        pair(Item::Content, it.content);
        pair(Item::ContentSelected, it.content_selected);
        pair(Item::Menu, it.menu);
        pair(Item::MenuSelected, it.menu_selected);
        pair(Item::ButtonClose, it.button_close);
        self.colors[Item::DesktopFrame as usize] = it.desktop_frame & 0x0F;
        self.colors[Item::WindowBorder as usize] = it.window_border & 0x0F;
        self.colors[Item::ContentDim as usize] = DERIVED;
        self.colors[Item::MenuDim as usize] = DERIVED;
        for (k, item) in ICON_ITEMS {
            self.colors[item as usize] = it.icons[k as usize] & 0x0F;
        }
        let rgb = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
        self.palette = p.palette().map(rgb);
        self.accent = rgb(p.accent());
        self.eye = eye_for(p);
    }

    fn find(name: &str) -> Option<&'static ItemInfo> {
        ITEMS.iter().find(|i| i.name.eq_ignore_ascii_case(name))
    }

    /// Changes one setting: `name` and its value as words, e.g. `desktop` `white on blue`,
    /// `icon.dir` `yellow`, `palette.blue` `#1e3a8a`, `clock` `12h`.
    pub fn set(&mut self, name: &str, value: &[&str]) -> Result<(), String> {
        let color = |word: &str| {
            Color::from_name(word).ok_or_else(|| format!("unknown color: {word} (see 'color -l')"))
        };
        if let Some(info) = Self::find(name) {
            let at = info.item as usize;
            let words: Vec<&str> = value.iter().copied().filter(|w| !w.eq_ignore_ascii_case("on")).collect();
            match (info.base, &words[..]) {
                (Some(_), [word]) if word.eq_ignore_ascii_case("derived") => {
                    if !DERIVABLE.contains(&info.item) {
                        return Err(format!("{}: only {} can be derived", info.name, "content.dim and menu.dim"));
                    }
                    self.colors[at] = DERIVED;
                }
                (Some(_), [fg]) => self.colors[at] = color(fg)? as u8,
                (None, [fg]) => self.colors[at] = (self.colors[at] & 0xF0) | color(fg)? as u8,
                (None, [fg, bg]) => self.colors[at] = vga::attr(color(fg)?, color(bg)?),
                (Some(_), _) => return Err(format!("{}: give one color (its background is {}'s)", info.name, ITEMS[info.base.unwrap() as usize].name)),
                (None, _) => return Err(format!("{}: give a color, or two: <text> on <background>", info.name)),
            }
            return Ok(());
        }
        let lower = name.to_ascii_lowercase();
        if let Some(color_name) = lower.strip_prefix("palette.") {
            let index = color(color_name)? as usize;
            let [word] = value else { return Err(format!("{name}: give one color value, e.g. #1e3a8a")) };
            self.palette[index] = if word.eq_ignore_ascii_case("default") {
                Theme::DEFAULT.palette[index]
            } else {
                parse_rgb(word).ok_or_else(|| format!("{name}: not a color value: {word} (use #rrggbb)"))?
            };
            return Ok(());
        }
        let switch = |word: &str| match word.to_ascii_lowercase().as_str() {
            "on" | "yes" => Ok(true),
            "off" | "no" => Ok(false),
            _ => Err(format!("{name}: say on or off")),
        };
        match (lower.as_str(), value) {
            ("clock", [word]) => {
                self.clock_12h = match word.to_ascii_lowercase().as_str() {
                    "12h" | "12" => true,
                    "24h" | "24" => false,
                    _ => return Err(String::from("clock: say 24h or 12h")),
                }
            }
            ("clock.seconds", [word]) => self.clock_seconds = switch(word)?,
            ("clock.date", [word]) => self.clock_date = switch(word)?,
            ("cursor", [word]) => {
                self.cursor = match word.to_ascii_lowercase().as_str() {
                    "underline" => CursorShape::Underline,
                    "block" => CursorShape::Block,
                    _ => return Err(String::from("cursor: say underline or block")),
                }
            }
            ("accent", [word]) => {
                self.accent = parse_rgb(word).ok_or_else(|| format!("accent: not a color value: {word} (use #rrggbb)"))?
            }
            // `default` is what older theme.cfg files say: black now, as `none`
            ("wallpaper", [word]) if word.eq_ignore_ascii_case("none") || word.eq_ignore_ascii_case("default") => {
                self.wallpaper = Wallpaper::None
            }
            ("wallpaper", [word]) if word.eq_ignore_ascii_case("eye") => self.wallpaper = Wallpaper::Eye,
            ("wallpaper", [_, ..]) => {
                // a path may hold spaces: the words are joined again
                let path = value.join(" ");
                if !path.starts_with('/') {
                    return Err(String::from("wallpaper: give none or a picture's full path, e.g. /pictures/wallpapers/sunset.bmp"));
                }
                self.wallpaper = Wallpaper::picture(&path)
                    .ok_or_else(|| format!("wallpaper: the path is longer than {WALLPAPER_PATH_MAX} characters"))?;
            }
            ("wallpaper.mode", [word]) => {
                self.wallpaper_mode = WallpaperMode::from_name(word)
                    .ok_or_else(|| String::from("wallpaper.mode: say fill, fit, center or tile"))?
            }
            (n, [word]) if n.starts_with("eye.") => {
                let k = EYE_NAMES.iter().position(|e| *e == &n[4..]).ok_or_else(|| format!("unknown setting: {name} (see 'theme')"))?;
                self.eye[k] = parse_rgb(word).ok_or_else(|| format!("{name}: not a color value: {word} (use #rrggbb)"))?;
            }
            ("effects", [word]) => {
                self.effects = crate::wm::effects::Level::from_name(word)
                    .ok_or_else(|| String::from("effects: say all, windows or off"))?
            }
            ("clock" | "clock.seconds" | "clock.date" | "cursor" | "accent" | "wallpaper" | "wallpaper.mode" | "effects" | "eye.sclera" | "eye.vein" | "eye.iris" | "eye.ring" | "eye.pupil", _) => {
                return Err(format!("{name}: give one value"))
            }
            _ => return Err(format!("unknown setting: {name} (see 'theme')")),
        }
        Ok(())
    }

    /// The eye wallpaper's colours.
    pub fn eye_colors(&self) -> gfx::ui::eye::EyeColors {
        let c = |k: usize| pack_rgb(self.eye[k]);
        gfx::ui::eye::EyeColors { sclera: c(0), vein: c(1), iris: c(2), ring: c(3), pupil: c(4) }
    }

    /// The value of a setting as `set` takes it.
    pub fn value(&self, name: &str) -> Option<String> {
        if let Some(info) = Self::find(name) {
            let byte = self.colors[info.item as usize];
            return Some(match info.base {
                Some(_) if byte == DERIVED => String::from("derived"),
                Some(_) => String::from(Color::from_index(byte).name()),
                None => format!("{} on {}", Color::from_index(byte).name(), Color::from_index(byte >> 4).name()),
            });
        }
        let lower = name.to_ascii_lowercase();
        if let Some(color_name) = lower.strip_prefix("palette.") {
            let [r, g, b] = self.palette[Color::from_name(color_name)? as usize];
            return Some(format!("#{r:02x}{g:02x}{b:02x}"));
        }
        let on_off = |b: bool| String::from(if b { "on" } else { "off" });
        Some(match lower.as_str() {
            "clock" => String::from(if self.clock_12h { "12h" } else { "24h" }),
            "clock.seconds" => on_off(self.clock_seconds),
            "clock.date" => on_off(self.clock_date),
            "cursor" => String::from(if self.cursor == CursorShape::Block { "block" } else { "underline" }),
            "accent" => {
                let [r, g, b] = self.accent;
                format!("#{r:02x}{g:02x}{b:02x}")
            }
            "wallpaper" => String::from(if self.wallpaper == Wallpaper::Eye { "eye" } else { self.wallpaper.path().unwrap_or("none") }),
            n if n.starts_with("eye.") => {
                let k = EYE_NAMES.iter().position(|e| *e == &n[4..])?;
                let [r, g, b] = self.eye[k];
                format!("#{r:02x}{g:02x}{b:02x}")
            }
            "wallpaper.mode" => String::from(self.wallpaper_mode.name()),
            "effects" => String::from(self.effects.name()),
            _ => return None,
        })
    }

    /// Every setting's name, in the order the file lists them.
    pub fn names() -> Vec<String> {
        let mut names: Vec<String> = ITEMS.iter().map(|i| String::from(i.name)).collect();
        names.extend(Color::ALL.iter().map(|(n, _)| format!("palette.{n}")));
        names.extend(OPTIONS.iter().map(|(n, ..)| String::from(*n)));
        names
    }

    /// The contents of `/system/theme.cfg`.
    pub fn to_config(&self) -> String {
        let mut text = String::from(
            "# The system's looks, written by 'theme' (see /docs/commands/screen.txt).\n\
             # It is read at start-up; you can edit it too. One setting per line:\n\
             #   <item> <color> [on <background>]   colors (see 'color -l')\n\
             #   palette.<color> #rrggbb            what a color looks like\n",
        );
        for name in Self::names() {
            let value = self.value(&name).unwrap_or_default();
            text.push_str(&format!("{name:<20}{value}\n"));
        }
        text
    }

    /// Reads a theme file. Lines it cannot use are skipped and reported.
    pub fn parse(text: &str) -> (Theme, Vec<String>) {
        let mut theme = Theme::DEFAULT;
        let mut errors = Vec::new();
        for (number, line) in text.lines().enumerate() {
            let words: Vec<&str> = line.split_whitespace().collect();
            let Some((name, value)) = words.split_first() else { continue };
            if name.starts_with('#') {
                continue;
            }
            if let Err(e) = theme.set(name, value) {
                errors.push(format!("line {}: {e}", number + 1));
            }
        }
        (theme, errors)
    }
}

fn pack_rgb([r, g, b]: [u8; 3]) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// `#rrggbb` (or `rrggbb`) as red, green and blue.
pub fn parse_rgb(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

/// The windowed desktop's icon colours (`gfx::ui::IconColor`) and the items that hold them.
const ICON_ITEMS: [(IconColor, Item); gfx::ui::ICON_COLORS] = [
    (IconColor::Terminal, Item::IconTerminal),
    (IconColor::Files, Item::IconFiles),
    (IconColor::Editor, Item::IconEditor),
    (IconColor::Hex, Item::IconHex),
    (IconColor::Paint, Item::IconPaint),
    (IconColor::Image, Item::IconImage),
    (IconColor::ThreeD, Item::Icon3d),
    (IconColor::Model, Item::IconModel),
    (IconColor::Tasks, Item::IconTasks),
    (IconColor::Up, Item::IconUp),
    (IconColor::Dir, Item::IconDir),
    (IconColor::Text, Item::IconText),
    (IconColor::Asm, Item::IconAsm),
    (IconColor::Vex, Item::IconVex),
    (IconColor::Script, Item::IconScript),
    (IconColor::Sys, Item::IconSys),
    (IconColor::Boot, Item::IconBoot),
    (IconColor::Raw, Item::IconRaw),
];

/// A `gfx` palette (`0xRRGGBB` per colour) as `theme` stores it.
const fn rgb_palette(p: [u32; 16]) -> [[u8; 3]; 16] {
    let mut out = [[0u8; 3]; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = [(p[i] >> 16) as u8, (p[i] >> 8) as u8, p[i] as u8];
        i += 1;
    }
    out
}

/// Classic's palette (D-012), as `theme` stores it.
const CLASSIC_PALETTE: [[u8; 3]; 16] = rgb_palette(gfx::ui::preset::CLASSIC_PALETTE);

/// Ready-made looks: their names, and the settings of the shell, the editors and the text
/// desktop that differ from classic's. Everything else (the chrome items, the icons, the
/// palette and the accent) comes from the design's preset (`gfx::ui::preset`). The default,
/// `vex`, comes first.
pub const PRESETS: &[(&str, &[(&str, &str)])] = &[
    (
        "vex",
        &[
            ("editor.status", "lightgray on darkgray"),
            ("editor.dim", "magenta"),
            ("desktop.header", "white on magenta"),
            ("desktop.hint", "lightgray on darkgray"),
            ("desktop.message", "yellow on black"),
        ],
    ),
    ("classic", &[]),
    ("vga", &[]),
    (
        "dark",
        &[
            ("editor.status", "white on darkgray"),
            ("desktop.header", "white on darkgray"),
            ("desktop.hint", "cyan on black"),
            ("desktop.message", "yellow on black"),
        ],
    ),
    (
        "light",
        &[
            ("editor", "black on white"),
            ("editor.status", "white on blue"),
            ("editor.dim", "lightgray"),
            ("desktop.header", "white on blue"),
            ("desktop.hint", "blue on white"),
            ("desktop.message", "red on white"),
        ],
    ),
    (
        "amber",
        &[
            ("editor", "yellow on black"),
            ("editor.status", "black on yellow"),
            ("editor.dim", "brown"),
            ("desktop.header", "black on yellow"),
            ("desktop.hint", "brown on black"),
            ("desktop.message", "white on black"),
        ],
    ),
];

pub fn preset(name: &str) -> Option<Theme> {
    let (_, changes) = PRESETS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?;
    let look = Preset::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))?;
    let mut theme = Theme::CLASSIC;
    theme.set_look(look);
    for (setting, value) in changes.iter() {
        let words: Vec<&str> = value.split_whitespace().collect();
        theme.set(setting, &words).expect("bad preset");
    }
    Some(theme)
}

static THEME: SpinLock<Theme> = SpinLock::new(Theme::DEFAULT);

pub fn current() -> Theme {
    *THEME.lock()
}

/// The full color byte of `item` in the current theme.
pub fn attr(item: Item) -> u8 {
    THEME.lock().attr(item)
}

/// Makes `theme` the current one: the palette and cursor change at once, terminals showing the
/// old shell colors take the new ones, and the desktop and the editors draw themselves again.
pub fn apply(theme: Theme) {
    let old = core::mem::replace(&mut *THEME.lock(), theme);
    crate::console::retheme(old.attr(Item::Shell), theme.attr(Item::Shell), theme.palette, theme.cursor);
    display::touch();
}

/// Reads `CONFIG_PATH` and applies it. Returns the problems found in the file, if any.
pub fn load() -> Vec<String> {
    let Ok(data) = fs::with(|fs| fs.read(CONFIG_PATH)) else {
        apply(current());
        return Vec::new();
    };
    let (theme, errors) = Theme::parse(&String::from_utf8_lossy(&data));
    apply(theme);
    errors
}

pub fn save() -> fs::Result<()> {
    let text = current().to_config();
    fs::with(|fs| fs.write(CONFIG_PATH, text.as_bytes()))
}
