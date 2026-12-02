//! The six looks of the design (`desktop-remake-layouts.md` 1.2 and 1.3): vex (the default),
//! classic, dark, light, amber and vga, as palettes plus the colour of every chrome item by palette index, resolved to a
//! [`Look`]. The kernel's theme holds the same items (settable by `theme`); [`Look::from_indices`]
//! is how it resolves them, so the host tests and the kernel draw with the same colours.

use super::{IconColor, Look, Pair, ICON_COLORS};

/// The 16 colours by index, in VGA order.
pub mod color {
    pub const BLACK: u8 = 0;
    pub const BLUE: u8 = 1;
    pub const GREEN: u8 = 2;
    pub const CYAN: u8 = 3;
    pub const RED: u8 = 4;
    pub const MAGENTA: u8 = 5;
    pub const BROWN: u8 = 6;
    pub const LIGHTGRAY: u8 = 7;
    pub const DARKGRAY: u8 = 8;
    pub const LIGHTBLUE: u8 = 9;
    pub const LIGHTGREEN: u8 = 10;
    pub const LIGHTCYAN: u8 = 11;
    pub const LIGHTRED: u8 = 12;
    pub const PINK: u8 = 13;
    pub const YELLOW: u8 = 14;
    pub const WHITE: u8 = 15;
}
use color::*;

/// A preset's name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Preset {
    Classic,
    Dark,
    Light,
    Amber,
    Vga,
    /// Vexar's black and purple (D-021), the default.
    Vex,
}

impl Preset {
    pub const ALL: [Preset; 6] = [Preset::Classic, Preset::Dark, Preset::Light, Preset::Amber, Preset::Vga, Preset::Vex];

    /// The looks a new system starts with (D-021).
    pub const DEFAULT: Preset = Preset::Vex;

    pub fn name(self) -> &'static str {
        match self {
            Preset::Classic => "classic",
            Preset::Dark => "dark",
            Preset::Light => "light",
            Preset::Amber => "amber",
            Preset::Vga => "vga",
            Preset::Vex => "vex",
        }
    }

    /// The preset's RGB palette.
    pub fn palette(self) -> [u32; 16] {
        let mut p = CLASSIC_PALETTE;
        match self {
            Preset::Classic => {}
            Preset::Dark => {
                p[BLACK as usize] = 0x14161A;
                p[DARKGRAY as usize] = 0x34373E;
            }
            Preset::Light => {
                p[LIGHTGRAY as usize] = 0xB9C2CF;
                p[WHITE as usize] = 0xF4F4F0;
            }
            Preset::Amber => {
                p[BROWN as usize] = 0x8A5A00;
                p[YELLOW as usize] = 0xFFB000;
                p[WHITE as usize] = 0xFFD890;
            }
            Preset::Vga => p = VGA_PALETTE,
            Preset::Vex => p = VEX_PALETTE,
        }
        p
    }

    pub fn accent(self) -> u32 {
        match self {
            Preset::Classic => 0x3A78E0,
            Preset::Dark => 0x5FD3E0,
            Preset::Light => 0x2F6FDB,
            Preset::Amber => 0xFFD890,
            Preset::Vga => 0x5555FF,
            // vexar.gr's link purple: lighter than the brand purple of the selections, so a focus
            // ring shows on them
            Preset::Vex => 0xB794FF,
        }
    }

    /// Every item by palette index.
    pub fn items(self) -> Items {
        let i = self as usize;
        let pick = |col: [(u8, u8); 6]| col[i];
        let fg = |col: [u8; 6]| col[i];
        let p = |f: u8, b: u8| (f, b);
        let sel = [p(WHITE, BLUE), p(BLACK, LIGHTCYAN), p(WHITE, BLUE), p(BLACK, YELLOW), p(WHITE, BLUE), p(WHITE, MAGENTA)];
        let face = [p(BLACK, LIGHTGRAY), p(LIGHTGRAY, DARKGRAY), p(BLACK, LIGHTGRAY), p(YELLOW, BLACK), p(BLACK, LIGHTGRAY), p(LIGHTGRAY, DARKGRAY)];
        let sheet = [p(BLACK, LIGHTGRAY), p(LIGHTGRAY, DARKGRAY), p(BLACK, WHITE), p(YELLOW, BLACK), p(BLACK, LIGHTGRAY), p(LIGHTGRAY, DARKGRAY)];
        Items {
            shell: pick([p(LIGHTGRAY, BLACK), p(LIGHTGRAY, BLACK), p(BLACK, WHITE), p(YELLOW, BLACK), p(LIGHTGRAY, BLACK), p(LIGHTGRAY, BLACK)]),
            desktop: pick([p(WHITE, CYAN), p(WHITE, BLACK), p(BLACK, LIGHTGRAY), p(YELLOW, BLACK), p(WHITE, BLUE), p(WHITE, BLACK)]),
            desktop_selected: pick([p(WHITE, BLUE), p(BLACK, LIGHTCYAN), p(WHITE, BLUE), p(BLACK, YELLOW), p(BLUE, WHITE), p(WHITE, MAGENTA)]),
            desktop_frame: fg([LIGHTCYAN, LIGHTCYAN, BLUE, WHITE, YELLOW, PINK]),
            taskbar: pick(face),
            taskbar_active: pick(sel),
            taskbar_clock: pick([p(BLACK, LIGHTGRAY), p(WHITE, DARKGRAY), p(BLACK, WHITE), p(BLACK, YELLOW), p(BLACK, CYAN), p(WHITE, DARKGRAY)]),
            switcher: pick(face),
            switcher_selected: pick(sel),
            window: pick(sheet),
            window_active: pick(sel),
            window_inactive: pick([p(WHITE, DARKGRAY), p(LIGHTGRAY, BLACK), p(BLACK, LIGHTGRAY), p(WHITE, DARKGRAY), p(WHITE, DARKGRAY), p(LIGHTGRAY, DARKGRAY)]),
            window_border: fg([BLACK, BLACK, BLACK, YELLOW, BLACK, BLACK]),
            content: pick([p(BLACK, WHITE), p(LIGHTGRAY, BLACK), p(BLACK, WHITE), p(YELLOW, BLACK), p(BLACK, WHITE), p(LIGHTGRAY, BLACK)]),
            content_selected: pick(sel),
            menu: pick(sheet),
            menu_selected: pick(sel),
            button_close: pick([p(WHITE, RED), p(WHITE, RED), p(WHITE, RED), p(BLACK, WHITE), p(WHITE, RED), p(WHITE, RED)]),
            icons: self.icons(),
        }
    }

    /// The `icon.*` items, in [`IconColor`] order: today's per-preset values for the existing
    /// ones (vga keeps today's classic), the design's for the new ones.
    fn icons(self) -> [u8; ICON_COLORS] {
        // Today's classic (the vga preset keeps them; classic and dark too, "as today").
        let today = [
            LIGHTGREEN, LIGHTCYAN, LIGHTBLUE, LIGHTRED, LIGHTGREEN, PINK, LIGHTCYAN, LIGHTGREEN, LIGHTBLUE, LIGHTGRAY, YELLOW, WHITE,
            LIGHTCYAN, LIGHTGREEN, PINK, LIGHTRED, LIGHTRED, BROWN,
        ];
        let mut c = today;
        let set = |c: &mut [u8; ICON_COLORS], k: IconColor, v: u8| c[k as usize] = v;
        match self {
            Preset::Classic | Preset::Vga => {}
            Preset::Dark => set(&mut c, IconColor::Text, LIGHTGRAY),
            Preset::Vex => {
                set(&mut c, IconColor::Text, LIGHTGRAY);
                set(&mut c, IconColor::Vex, PINK);
            }
            Preset::Light => {
                for (k, v) in [
                    (IconColor::Terminal, GREEN),
                    (IconColor::Files, BLUE),
                    (IconColor::Editor, BLUE),
                    (IconColor::Hex, RED),
                    (IconColor::Paint, GREEN),
                    (IconColor::Image, MAGENTA),
                    (IconColor::ThreeD, CYAN),
                    (IconColor::Model, GREEN),
                    (IconColor::Tasks, MAGENTA),
                    (IconColor::Up, DARKGRAY),
                    (IconColor::Dir, BROWN),
                    (IconColor::Text, BLACK),
                    (IconColor::Asm, CYAN),
                    (IconColor::Vex, GREEN),
                    (IconColor::Script, MAGENTA),
                    (IconColor::Sys, RED),
                    (IconColor::Boot, RED),
                    (IconColor::Raw, BROWN),
                ] {
                    set(&mut c, k, v);
                }
            }
            Preset::Amber => {
                for (k, v) in [
                    (IconColor::Terminal, YELLOW),
                    (IconColor::Files, YELLOW),
                    (IconColor::Editor, YELLOW),
                    (IconColor::Hex, WHITE),
                    (IconColor::Paint, YELLOW),
                    (IconColor::Image, YELLOW),
                    (IconColor::ThreeD, WHITE),
                    (IconColor::Model, YELLOW),
                    (IconColor::Tasks, YELLOW),
                    (IconColor::Up, BROWN),
                    (IconColor::Dir, WHITE),
                    (IconColor::Text, YELLOW),
                    (IconColor::Asm, YELLOW),
                    (IconColor::Vex, WHITE),
                    (IconColor::Script, YELLOW),
                    (IconColor::Sys, WHITE),
                    (IconColor::Boot, WHITE),
                    (IconColor::Raw, BROWN),
                ] {
                    set(&mut c, k, v);
                }
            }
        }
        c
    }

    /// The preset as RGB.
    pub fn look(self) -> Look {
        Look::from_indices(&self.palette(), self.accent(), &self.items())
    }
}

/// Every chrome item as palette indices: `(fg, bg)` pairs and foreground-only colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Items {
    pub shell: (u8, u8),
    pub desktop: (u8, u8),
    pub desktop_selected: (u8, u8),
    pub desktop_frame: u8,
    pub taskbar: (u8, u8),
    pub taskbar_active: (u8, u8),
    pub taskbar_clock: (u8, u8),
    pub switcher: (u8, u8),
    pub switcher_selected: (u8, u8),
    pub window: (u8, u8),
    pub window_active: (u8, u8),
    pub window_inactive: (u8, u8),
    pub window_border: u8,
    pub content: (u8, u8),
    pub content_selected: (u8, u8),
    pub menu: (u8, u8),
    pub menu_selected: (u8, u8),
    pub button_close: (u8, u8),
    pub icons: [u8; ICON_COLORS],
}

impl Look {
    /// Resolves items given as palette indices (only the low 4 bits count). The dimmed colours
    /// are derived.
    pub fn from_indices(palette: &[u32; 16], accent: u32, it: &Items) -> Look {
        let c = |i: u8| palette[(i & 15) as usize] & 0x00FF_FFFF;
        let pair = |(f, b): (u8, u8)| Pair::new(c(f), c(b));
        let mut icons = [0u32; ICON_COLORS];
        for (rgb, &i) in icons.iter_mut().zip(it.icons.iter()) {
            *rgb = c(i);
        }
        Look {
            black: c(BLACK),
            white: c(WHITE),
            accent: accent & 0x00FF_FFFF,
            shell: pair(it.shell),
            desktop: pair(it.desktop),
            desktop_selected: pair(it.desktop_selected),
            desktop_frame: c(it.desktop_frame),
            taskbar: pair(it.taskbar),
            taskbar_active: pair(it.taskbar_active),
            taskbar_clock: pair(it.taskbar_clock),
            switcher: pair(it.switcher),
            switcher_selected: pair(it.switcher_selected),
            window: pair(it.window),
            window_active: pair(it.window_active),
            window_inactive: pair(it.window_inactive),
            window_border: c(it.window_border),
            content: pair(it.content),
            content_selected: pair(it.content_selected),
            content_dim: None,
            menu: pair(it.menu),
            menu_selected: pair(it.menu_selected),
            menu_dim: None,
            button_close: pair(it.button_close),
            icons,
        }
    }
}

/// Classic's palette (D-012).
pub const CLASSIC_PALETTE: [u32; 16] = [
    0x000000, 0x1C3F94, 0x2E8B3E, 0x0F7480, 0xB3262B, 0x8E3A8C, 0xB5731A, 0xC0C0C0, 0x5F5F5F, 0x5B8CFF, 0x5FD36B, 0x5FD3E0,
    0xF0605A, 0xF07FD0, 0xF5D547, 0xFFFFFF,
];

/// Vex's palette (D-021): vexar.gr's colours (`Vexar.gr/public/assets/css/style.css`, `:root`)
/// where the site has one for the slot, classic's elsewhere. black = `--bg`, magenta = `--primary`
/// (the purple of the V logo), pink = `--link`, lightgray = `--text`, darkgray = `--surface-2`,
/// lightblue = `--info`, lightgreen = `--success`, lightred = `--danger`, yellow = `--warning`.
pub const VEX_PALETTE: [u32; 16] = [
    0x0C0C0E, 0x1C3F94, 0x2E8B3E, 0x0F7480, 0xB3262B, 0x8B47F5, 0xB5731A, 0xDEDEE3, 0x222226, 0x7CB0FF, 0x4FC27A, 0x5FD3E0,
    0xF2555A, 0xB794FF, 0xF0B232, 0xFFFFFF,
];

/// The standard VGA palette (the `vga` preset, today's colours).
pub const VGA_PALETTE: [u32; 16] = [
    0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xAA5500, 0xAAAAAA, 0x555555, 0x5555FF, 0x55FF55, 0x55FFFF,
    0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
];
