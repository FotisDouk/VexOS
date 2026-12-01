//! Pixel art: the 16x16 icons (design section 12) and the chrome's glyphs (section 5.2), drawn at
//! any scale from letter maps.
//!
//! Icon letters: `.` transparent, `o` outline = darken(body, 96), `b` body = the icon's theme item,
//! `l` light = lighten(body, 64), `d` dark = darken(body, 64), `p` paper = `content` bg, `k` ink =
//! `content` fg, `w` palette white, `s`/`t` = `shell` bg/fg. Glyph letters: `x` the colour given,
//! `v` the accent.

use super::{centre, IconColor, Look, Scale};
use crate::canvas::Canvas;
use crate::rect::Rect;

/// Draws a letter map with its top-left at `x`, `y`: each letter covers `unit` u (so a 16-letter
/// row is 16 u wide at `unit` 1, 32 u at 2), its edges converted with `s`. `color` gives a
/// letter's RGB, or `None` to leave the pixels alone.
pub fn draw_map(c: &mut Canvas, rows: &[&str], x: i32, y: i32, unit: i32, s: Scale, color: impl Fn(u8) -> Option<u32>) {
    for (j, row) in rows.iter().enumerate() {
        let j = j as i32;
        let (y0, y1) = (y as i64 + s.px(j * unit) as i64, y as i64 + s.px((j + 1) * unit) as i64);
        for (i, ch) in row.bytes().enumerate() {
            let Some(rgb) = color(ch) else { continue };
            let i = i as i32;
            let (x0, x1) = (x as i64 + s.px(i * unit) as i64, x as i64 + s.px((i + 1) * unit) as i64);
            c.fill_rect(super::edges(x0, y0, x1, y1), rgb);
        }
    }
}

/// An icon's drawing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Terminal,
    Files,
    Editor,
    Hex,
    Paint,
    ImageViewer,
    Demo3d,
    ModelViewer,
    Tasks,
    Folder,
    Text,
    Program,
    Picture,
    Model,
    Generic,
}

/// An icon: a drawing tinted by a theme item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Icon {
    pub shape: Shape,
    pub color: IconColor,
}

impl Icon {
    pub const TERMINAL: Icon = Icon { shape: Shape::Terminal, color: IconColor::Terminal };
    pub const FILES: Icon = Icon { shape: Shape::Files, color: IconColor::Files };
    pub const EDITOR: Icon = Icon { shape: Shape::Editor, color: IconColor::Editor };
    pub const HEX: Icon = Icon { shape: Shape::Hex, color: IconColor::Hex };
    pub const PAINT: Icon = Icon { shape: Shape::Paint, color: IconColor::Paint };
    pub const IMAGE_VIEWER: Icon = Icon { shape: Shape::ImageViewer, color: IconColor::Image };
    pub const DEMO_3D: Icon = Icon { shape: Shape::Demo3d, color: IconColor::ThreeD };
    pub const MODEL_VIEWER: Icon = Icon { shape: Shape::ModelViewer, color: IconColor::Model };
    pub const TASKS: Icon = Icon { shape: Shape::Tasks, color: IconColor::Tasks };
    pub const FOLDER: Icon = Icon { shape: Shape::Folder, color: IconColor::Dir };
    pub const TEXT: Icon = Icon { shape: Shape::Text, color: IconColor::Text };
    pub const VEX: Icon = Icon { shape: Shape::Program, color: IconColor::Vex };
    pub const ASM: Icon = Icon { shape: Shape::Program, color: IconColor::Asm };
    pub const SCRIPT: Icon = Icon { shape: Shape::Program, color: IconColor::Script };
    pub const PICTURE: Icon = Icon { shape: Shape::Picture, color: IconColor::Image };
    pub const MODEL: Icon = Icon { shape: Shape::Model, color: IconColor::Model };
    pub const RAW: Icon = Icon { shape: Shape::Generic, color: IconColor::Raw };
    pub const SYS: Icon = Icon { shape: Shape::Generic, color: IconColor::Sys };
    pub const BOOT: Icon = Icon { shape: Shape::Generic, color: IconColor::Boot };

    /// The letter map.
    pub fn map(&self) -> &'static [&'static str; 16] {
        match self.shape {
            Shape::Terminal => &TERMINAL,
            Shape::Files => &FOLDER,
            Shape::Editor => &EDITOR,
            Shape::Hex => &HEX,
            Shape::Paint => &PAINT,
            Shape::ImageViewer => &IMAGE,
            Shape::Demo3d => &DEMO3D,
            Shape::ModelViewer => &VIEWER3D,
            Shape::Tasks => &TASKS,
            Shape::Folder => &FOLDER,
            Shape::Text => &TEXT,
            Shape::Program => &PROGRAM,
            Shape::Picture => &PICTURE,
            Shape::Model => &MODEL,
            Shape::Generic => &GENERIC,
        }
    }

    /// The RGB of a letter, or `None` for transparent (and unknown letters).
    pub fn letter(&self, look: &Look, ch: u8) -> Option<u32> {
        let body = look.icon(self.color);
        Some(match ch {
            b'o' => look.darken(body, 96),
            b'b' => body,
            b'l' => look.lighten(body, 64),
            b'd' => look.darken(body, 64),
            b'p' => look.content.bg,
            b'k' => look.content.fg,
            b'w' => look.white,
            b's' => look.shell.bg,
            b't' => look.shell.fg,
            _ => return None,
        })
    }

    /// Draws the icon at `x`, `y`: 16 u square at `unit` 1, 32 u at 2. `dim` darkens it by
    /// 96/256 (a minimised window's taskbar button).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, c: &mut Canvas, look: &Look, s: Scale, x: i32, y: i32, unit: i32, dim: bool) {
        draw_map(c, self.map(), x, y, unit, s, |ch| {
            self.letter(look, ch).map(|rgb| if dim { look.darken(rgb, 96) } else { rgb })
        });
    }
}

/// Draws a glyph map (`x` in `fg`, `v` in the accent) with its top-left at `x`, `y`, 1 u per
/// letter.
pub fn draw_glyph(c: &mut Canvas, look: &Look, s: Scale, map: &[&str], x: i32, y: i32, fg: u32) {
    draw_map(c, map, x, y, 1, s, |ch| match ch {
        b'x' => Some(fg),
        b'v' => Some(look.accent),
        _ => None,
    });
}

/// The rectangle of a `w` x `h` u glyph centred in `rect` (rounded toward the top-left).
pub fn centered(rect: Rect, s: Scale, w: i32, h: i32) -> (i32, i32) {
    (centre(rect.x, rect.w, s.px(w)), centre(rect.y, rect.h, s.px(h)))
}

// ---- the title-bar buttons, 10x10 ----

pub const MINIMISE: [&str; 10] = [
    "..........",
    "..........",
    "..........",
    "..........",
    "..........",
    "..........",
    "..........",
    "..........",
    "xxxxxxxxxx",
    "..........",
];

pub const MAXIMISE: [&str; 10] = [
    "xxxxxxxxxx",
    "xxxxxxxxxx",
    "x........x",
    "x........x",
    "x........x",
    "x........x",
    "x........x",
    "x........x",
    "x........x",
    "xxxxxxxxxx",
];

pub const RESTORE: [&str; 10] = [
    "..xxxxxxxx",
    "..xxxxxxxx",
    "..x......x",
    "xxxxxxxx.x",
    "xxxxxxxx.x",
    "x......xxx",
    "x......x..",
    "x......x..",
    "x......x..",
    "xxxxxxxx..",
];

pub const CLOSE: [&str; 10] = [
    "x........x",
    ".x......x.",
    "..x....x..",
    "...x..x...",
    "....xx....",
    "....xx....",
    "...x..x...",
    "..x....x..",
    ".x......x.",
    "x........x",
];

// ---- the taskbar, 16x16 and 12x12 ----

/// The Start mark: the V of the logo, in the accent.
pub const START_MARK: [&str; 16] = [
    "................",
    "................",
    "..vv........vv..",
    "..vvv......vvv..",
    "...vvv....vvv...",
    "...vvvv..vvvv...",
    "....vvv..vvv....",
    "....vvvvvvvv....",
    ".....vvvvvv.....",
    ".....vvvvvv.....",
    "......vvvv......",
    "......vvvv......",
    ".......vv.......",
    ".......vv.......",
    "................",
    "................",
];

pub const TASK_VIEW: [&str; 16] = [
    "................",
    "................",
    "................",
    ".xxxxxxxxxx.....",
    ".x........x.....",
    ".x........x.....",
    ".x...xxxxxxxxxx.",
    ".x...x....x...x.",
    ".x...x....x...x.",
    ".x...x....x...x.",
    ".x...x....x...x.",
    ".x...x....x...x.",
    ".xxxxxxxxxx...x.",
    ".....x........x.",
    ".....xxxxxxxxxx.",
    "................",
];

pub const TRAY_JOBS: [&str; 12] = [
    "............",
    ".xx.xxxxxxx.",
    ".xx.xxxxxxx.",
    "............",
    ".xx.xxxxxxx.",
    ".xx.xxxxxxx.",
    "............",
    ".xx.xxxxxxx.",
    ".xx.xxxxxxx.",
    "............",
    "............",
    "............",
];

pub const TRAY_EFFECTS: [&str; 12] = [
    "............",
    "....xxxx....",
    "...x...xx...",
    "..xxxxx..x..",
    "..x...x..x..",
    "..x...x.xx..",
    "..x...xxx...",
    "..xxxxx.....",
    "............",
    "............",
    "............",
    "............",
];

// ---- the icons, 16x16 ----

const TERMINAL: [&str; 16] = [
    "................",
    ".oooooooooooooo.",
    ".obbbbbbbbbbbbo.",
    ".osssssssssssso.",
    ".osttssssssssso.",
    ".ossttsssssssso.",
    ".osttssssssssso.",
    ".osssstttssssso.",
    ".osssssssssssso.",
    ".osssssssssssso.",
    ".osssssssssssso.",
    ".osssssssssssso.",
    ".osssssssssssso.",
    ".oooooooooooooo.",
    "................",
    "................",
];

const FOLDER: [&str; 16] = [
    "................",
    ".oooooo.........",
    "ollllllo........",
    "oooooooooooooooo",
    "oppppppppppppppo",
    "olbbbbbbbbbbbbdo",
    "olbbbbbbbbbbbbdo",
    "olbbbbbbbbbbbbdo",
    "olbbbbbbbbbbbbdo",
    "olbbbbbbbbbbbbdo",
    "olbbbbbbbbbbbbdo",
    "olbbbbbbbbbbbbdo",
    "oddddddddddddddo",
    "oooooooooooooooo",
    "................",
    "................",
];

const EDITOR: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..opkkkkkkkkpo..",
    "..op........po..",
    "..opkkkkkkkkpbb.",
    "..op........bb..",
    "..opkkkkkk.bbo..",
    "..op......bbpo..",
    "..op.....bb.po..",
    "..op....oo..po..",
    "..oooooooooooo..",
    "................",
];

const HEX: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..opbb.bb.bbpo..",
    "..op........po..",
    "..opbb.bb.bbpo..",
    "..op........po..",
    "..opbb.bb...po..",
    "..op........po..",
    "..opbb.bb.bbpo..",
    "..opbb......po..",
    "..oooooooooooo..",
    "................",
];

const PAINT: [&str; 16] = [
    "................",
    "....oooooooo....",
    "..ooobbbbbbooo..",
    ".obbbbbbbbbbbbo.",
    "obbddbbbbbbbbbbo",
    "obbddbbllbbbbbbo",
    "obbbbbbbbwwbbbbo",
    "obbkkbbbbwwbbbbo",
    ".obkkbbbbbbbbbo.",
    ".oobbbbbbbbbbbo.",
    "..oooobbbbbbbo..",
    ".....obbbooooo..",
    ".....oooo.......",
    "................",
    "................",
    "................",
];

const IMAGE: [&str; 16] = [
    "................",
    "oooooooooooooooo",
    "ollllllllllllllo",
    "oll........bbllo",
    "oll........bbllo",
    "ollllllllllllllo",
    "o......d.......o",
    "o....ddd.....d.o",
    "o...ddddd...dd.o",
    "o.d.ddddd.dddddo",
    "oddddddddddddddo",
    "oddddddddddddddo",
    "oddddddddddddddo",
    "oooooooooooooooo",
    "................",
    "................",
];

const DEMO3D: [&str; 16] = [
    ".....ollllo.....",
    "....oolllloo....",
    "...ollllllllo...",
    "..oolllllllloo..",
    ".ollllllllllllo.",
    ".ollllllllllllo.",
    ".obbbbllllddddo.",
    ".obbbbllllddddo.",
    ".obbbbbbddddddo.",
    ".obbbbbbddddddo.",
    ".obbbbbbddddddo.",
    ".obbbbbbddddddo.",
    ".obbbbbbddddddo.",
    ".obbbbbbddddddo.",
    "..oobbbbddddoo..",
    "...obbbbddddo...",
];

const VIEWER3D: [&str; 16] = [
    "................",
    "......bbbbbbbbb.",
    ".....bb......bb.",
    "....b.b.....b.b.",
    "...b..b....b..b.",
    "..b...b...b...b.",
    ".bbbbbbbbb....b.",
    ".b....b..b....b.",
    ".b....b..b....b.",
    ".b....bbbbbbbbb.",
    ".b.......b...b..",
    ".b.......b..b...",
    ".b.......b.b....",
    ".b.......bb.....",
    ".bbbbbbbbb......",
    "................",
];

const TASKS: [&str; 16] = [
    "................",
    ".oooooooooooooo.",
    ".obbbbbbbbbbbbo.",
    ".oppppppppppppo.",
    ".oppppppppppppo.",
    ".oppppppppppbbo.",
    ".oppppppppppbbo.",
    ".oppppbbppppbbo.",
    ".oppppbbppppbbo.",
    ".oppppbbpbbpbbo.",
    ".opbbpbbpbbpbbo.",
    ".opbbpbbpbbpbbo.",
    ".opbbpbbpbbpbbo.",
    ".oooooooooooooo.",
    "................",
    "................",
];

const TEXT: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..opkkkkkkkkpo..",
    "..op........po..",
    "..opkkkkkkkkpo..",
    "..op........po..",
    "..opkkkkkk..po..",
    "..op........po..",
    "..opkkkkkkkkpo..",
    "..opkkkk....po..",
    "..oooooooooooo..",
    "................",
];

const PROGRAM: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..opbb......po..",
    "..op.bb.....po..",
    "..op..bb....po..",
    "..op.bb.....po..",
    "..opbb......po..",
    "..op....bbbbpo..",
    "..op........po..",
    "..op........po..",
    "..oooooooooooo..",
    "................",
];

const PICTURE: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..op.....bb.po..",
    "..op.....bb.po..",
    "..op........po..",
    "..op...d....po..",
    "..op..ddd...po..",
    "..op.ddddd.dpo..",
    "..opddddddddpo..",
    "..opddddddddpo..",
    "..oooooooooooo..",
    "................",
];

const MODEL: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..op...ll...po..",
    "..op..llll..po..",
    "..op.llllll.po..",
    "..op.bblldd.po..",
    "..op.bbbddd.po..",
    "..op.bbbddd.po..",
    "..op.bbbddd.po..",
    "..op..bbdd..po..",
    "..oooooooooooo..",
    "................",
];

const GENERIC: [&str; 16] = [
    "................",
    "..oooooooo......",
    "..opppppppo.....",
    "..oppppppppo....",
    "..opppppppppo...",
    "..oppppppppppo..",
    "..op........po..",
    "..op........po..",
    "..op........po..",
    "..op........po..",
    "..op........po..",
    "..op........po..",
    "..op........po..",
    "..op........po..",
    "..oooooooooooo..",
    "................",
];
