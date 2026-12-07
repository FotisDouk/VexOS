//! The windowed desktop's chrome, drawn as pure functions over a [`Canvas`]: window frames and
//! title bars, the taskbar, the Start menu, icons and glyphs, the wallpaper's modes, and the text
//! in the UI font. The measures and colours are the design's (`desktop-remake-layouts.md`); the
//! kernel lays out windows and calls these, and the host tests check them pixel by pixel.
//!
//! * **Units.** The design measures in `u`: one eighth of a text cell's width. At UI scale `S`
//!   (the display's text scale, 100 to 800 percent) a length of `n` u is `round(n x S)` pixels
//!   ([`Scale::px`]). Every function here takes rectangles in pixels and a [`Scale`], and places
//!   the parts inside them by converting edges, so neighbouring parts never overlap or leave gaps.
//! * **Colours** come from a [`Look`]: the theme's colour pairs resolved to RGB, plus the derived
//!   shades (edges, hover, pressed, dimmed text) computed as the design's section 1.1 says.

pub mod art;
pub mod deskicon;
pub mod dialog;
pub mod eye;
pub mod menu;
pub mod preset;
pub mod startmenu;
pub mod switcher;
pub mod taskbar;
pub mod taskview;
pub mod toast;
pub mod text;
pub mod wallpaper;
pub mod window;

use crate::canvas::Canvas;
use crate::rect::Rect;

pub use art::Icon;
pub use text::{Fit, UiText, Weight};

/// The UI scale in percent (100 to 800).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scale(u32);

impl Scale {
    pub const MIN: u32 = 100;
    pub const MAX: u32 = 800;
    pub const NORMAL: Scale = Scale(100);

    /// The scale `percent`, clamped to 100..=800.
    pub const fn new(percent: u32) -> Scale {
        Scale(if percent < Self::MIN {
            Self::MIN
        } else if percent > Self::MAX {
            Self::MAX
        } else {
            percent
        })
    }

    pub const fn percent(self) -> u32 {
        self.0
    }

    /// `u` units in pixels: `round(u x S)`, halves away from zero (the rounding the display uses
    /// for its cell size).
    pub const fn px(self, u: i32) -> i32 {
        let v = u as i64 * self.0 as i64;
        let r = if v >= 0 { (v + 50) / 100 } else { -((-v + 50) / 100) };
        if r > i32::MAX as i64 {
            i32::MAX
        } else if r < i32::MIN as i64 {
            i32::MIN
        } else {
            r as i32
        }
    }

    /// The pixel rectangle of a box at `x`, `y` (u) of `w` x `h` u, relative to `origin` (pixels):
    /// its edges are converted, not its size.
    pub fn rect(self, origin_x: i32, origin_y: i32, x: i32, y: i32, w: i32, h: i32) -> Rect {
        edges(
            origin_x as i64 + self.px(x) as i64,
            origin_y as i64 + self.px(y) as i64,
            origin_x as i64 + self.px(x.saturating_add(w)) as i64,
            origin_y as i64 + self.px(y.saturating_add(h)) as i64,
        )
    }
}

/// The rectangle with these edges (right and bottom exclusive), clamped to `i32`.
pub fn edges(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    let c = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64);
    let (x0, y0) = (c(x0), c(y0));
    Rect::new(x0 as i32, y0 as i32, c(x1 - x0).max(0) as i32, c(y1 - y0).max(0) as i32)
}

/// `a + b`, saturating (coordinates may be anything; drawing clips).
pub(crate) fn at(a: i32, b: i32) -> i32 {
    a.saturating_add(b)
}

/// Where a box of `size` starts when centred in `len` from `start` (rounded toward `start`).
pub(crate) fn centre(start: i32, len: i32, size: i32) -> i32 {
    (start as i64 + (len as i64 - size as i64) / 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// A foreground on a background, as RGB.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pair {
    pub fg: u32,
    pub bg: u32,
}

impl Pair {
    pub const fn new(fg: u32, bg: u32) -> Pair {
        Pair { fg, bg }
    }
}

/// The colour of each icon (the theme's `icon.*` items), indexed by [`IconColor`].
pub const ICON_COLORS: usize = 18;

/// Which theme item colours an icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconColor {
    Terminal,
    Files,
    Editor,
    Hex,
    Paint,
    Image,
    ThreeD,
    Model,
    Tasks,
    Up,
    Dir,
    Text,
    Asm,
    Vex,
    Script,
    Sys,
    Boot,
    Raw,
}

/// Every colour the chrome uses: the theme's items resolved to RGB, and the two palette ends the
/// derived shades are measured against.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Look {
    /// `palette.black` and `palette.white`: `darken` moves toward the one, `lighten` toward the other.
    pub black: u32,
    pub white: u32,
    pub accent: u32,
    pub shell: Pair,
    pub desktop: Pair,
    pub desktop_selected: Pair,
    pub desktop_frame: u32,
    pub taskbar: Pair,
    pub taskbar_active: Pair,
    pub taskbar_clock: Pair,
    pub switcher: Pair,
    pub switcher_selected: Pair,
    pub window: Pair,
    pub window_active: Pair,
    pub window_inactive: Pair,
    pub window_border: u32,
    pub content: Pair,
    pub content_selected: Pair,
    /// `None` = derived (see [`Look::content_dim`]).
    pub content_dim: Option<u32>,
    pub menu: Pair,
    pub menu_selected: Pair,
    /// `None` = derived (see [`Look::menu_dim`]).
    pub menu_dim: Option<u32>,
    pub button_close: Pair,
    pub icons: [u32; ICON_COLORS],
}

/// `c` moved `n`/256 of the way toward `toward`, per channel: `c + ((t - c) * n >> 8)` with an
/// arithmetic shift. With `toward` = white this is the design's `lighten`, with black `darken`
/// (`c - ((c - K) * n >> 8)`, the same value).
pub fn shade(c: u32, toward: u32, n: u32) -> u32 {
    let ch = |s: u32| {
        let (a, t) = (((c >> s) & 0xFF) as i32, ((toward >> s) & 0xFF) as i32);
        let v = if t >= a { a + (((t - a) * n as i32) >> 8) } else { a - (((a - t) * n as i32) >> 8) };
        (v.clamp(0, 255) as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// `fg` moved `n`/256 of the way toward `bg` (the dimmed text colour uses n = 102).
pub fn lerp(fg: u32, bg: u32, n: u32) -> u32 {
    shade(fg, bg, n)
}

impl Look {
    pub fn lighten(&self, c: u32, n: u32) -> u32 {
        shade(c, self.white, n)
    }

    pub fn darken(&self, c: u32, n: u32) -> u32 {
        shade(c, self.black, n)
    }

    /// The light edge of a raised face `f` (top and left).
    pub fn hi(&self, f: u32) -> u32 {
        self.lighten(f, 96)
    }

    /// The dark edge of a raised face `f` (bottom and right).
    pub fn lo(&self, f: u32) -> u32 {
        self.darken(f, 96)
    }

    pub fn hover(&self, f: u32) -> u32 {
        self.lighten(f, 24)
    }

    pub fn pressed(&self, f: u32) -> u32 {
        self.darken(f, 32)
    }

    /// Dimmed text on a pair: the theme's own value, or 102/256 of the way from fg to bg.
    pub fn dim(&self, pair: Pair) -> u32 {
        lerp(pair.fg, pair.bg, 102)
    }

    pub fn menu_dim(&self) -> u32 {
        self.menu_dim.unwrap_or_else(|| self.dim(self.menu))
    }

    pub fn content_dim(&self) -> u32 {
        self.content_dim.unwrap_or_else(|| self.dim(self.content))
    }

    pub fn icon(&self, c: IconColor) -> u32 {
        self.icons[c as usize]
    }
}

/// How a box's edges look (design rule 4).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    /// Light top and left, dark bottom and right.
    Raised,
    /// The light and dark edges swapped.
    Sunken,
}

/// Fills `rect` with `face`, then draws a 1 u `outline` (if any) and 1 u light and dark edges
/// inside it. Returns the rectangle inside the edges.
pub fn bevel(c: &mut Canvas, look: &Look, s: Scale, rect: Rect, face: u32, outline: Option<u32>, edge: Edge) -> Rect {
    c.fill_rect(rect, face);
    let mut r = rect;
    if let Some(o) = outline {
        ring(c, r, s.px(1), o);
        r = inset(r, s.px(1));
    }
    let (tl, br) = match edge {
        Edge::Raised => (look.hi(face), look.lo(face)),
        Edge::Sunken => (look.lo(face), look.hi(face)),
    };
    let t = s.px(1);
    // top and left first, so the bottom and right edges own the two far corners
    c.fill_rect(Rect::new(r.x, r.y, r.w, t.min(r.h)), tl);
    c.fill_rect(Rect::new(r.x, r.y, t.min(r.w), r.h), tl);
    c.fill_rect(edges(r.x as i64, r.bottom() - t as i64, r.right(), r.bottom()), br);
    c.fill_rect(edges(r.right() - t as i64, r.y as i64, r.right(), r.bottom()), br);
    inset(r, t)
}

/// A frame of thickness `t` just inside `rect`.
pub fn ring(c: &mut Canvas, rect: Rect, t: i32, rgb: u32) {
    c.rect_outline(rect, t, rgb);
}

/// `rect` shrunk by `t` on every side (empty when nothing is left).
pub fn inset(rect: Rect, t: i32) -> Rect {
    edges(
        rect.x as i64 + t as i64,
        rect.y as i64 + t as i64,
        rect.right() - t as i64,
        rect.bottom() - t as i64,
    )
}

/// The keyboard focus ring: 2 u of `accent` just inside `rect`.
pub fn focus_ring(c: &mut Canvas, look: &Look, s: Scale, rect: Rect) {
    ring(c, rect, s.px(2), look.accent);
}

/// The hard shadow of a box: the pixels that `rect` moved 4 u right and down would cover outside
/// `rect`, darkened by 96/256 (design rule 5).
pub fn shadow(c: &mut Canvas, look: &Look, s: Scale, rect: Rect) {
    let d = s.px(4) as i64;
    let (x0, y0, x1, y1) = (rect.x as i64, rect.y as i64, rect.right(), rect.bottom());
    darken_rect(c, look, edges(x1, y0 + d, x1 + d, y1 + d), 96);
    darken_rect(c, look, edges(x0 + d, y1, x1, y1 + d), 96);
}

/// Darkens every pixel of `rect` by `n`/256 toward `palette.black` (shadows, dimming).
pub fn darken_rect(c: &mut Canvas, look: &Look, rect: Rect, n: u32) {
    let r = rect.intersect(&c.bounds());
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            if let Some(p) = c.pixel(x, y) {
                c.set_pixel(x, y, look.darken(p, n));
            }
        }
    }
}

/// The WCAG contrast ratio of two colours, times 100 (450 = 4.5:1), in integer maths: the sRGB
/// curve comes from a table of the 256 channel values (relative luminance x 1e6).
pub fn contrast(a: u32, b: u32) -> u32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    // (L1 + 0.05) / (L2 + 0.05), L in millionths
    (((hi + 50_000) * 100 + (lo + 50_000) / 2) / (lo + 50_000)) as u32
}

/// Relative luminance x 1e6 (0..=1_000_000).
pub fn luminance(c: u32) -> u64 {
    let ch = |s: u32| LINEAR[((c >> s) & 0xFF) as usize] as u64;
    (2126 * ch(16) + 7152 * ch(8) + 722 * ch(0)) / 10_000
}

/// The sRGB transfer curve: `LINEAR[v]` = the linear value of channel `v`, x 1e6 (made once with
/// Python: `v/255/12.92` up to 0.04045, else `((v/255 + 0.055) / 1.055) ** 2.4`, rounded).
static LINEAR: [u32; 256] = [
        0, 304, 607, 911, 1214, 1518, 1821, 2125, 2428, 2732, 3035, 3347, 3677, 4025, 4391, 4777, 5182, 5605,
        6049, 6512, 6995, 7499, 8023, 8568, 9134, 9721, 10330, 10960, 11612, 12286, 12983, 13702, 14444,
        15209, 15996, 16807, 17642, 18500, 19382, 20289, 21219, 22174, 23153, 24158, 25187, 26241, 27321,
        28426, 29557, 30713, 31896, 33105, 34340, 35601, 36889, 38204, 39546, 40915, 42311, 43735, 45186,
        46665, 48172, 49707, 51269, 52861, 54480, 56128, 57805, 59511, 61246, 63010, 64803, 66626, 68478,
        70360, 72272, 74214, 76185, 78187, 80220, 82283, 84376, 86500, 88656, 90842, 93059, 95307, 97587,
        99899, 102242, 104616, 107023, 109462, 111932, 114435, 116971, 119538, 122139, 124772, 127438,
        130136, 132868, 135633, 138432, 141263, 144128, 147027, 149960, 152926, 155926, 158961, 162029,
        165132, 168269, 171441, 174647, 177888, 181164, 184475, 187821, 191202, 194618, 198069, 201556,
        205079, 208637, 212231, 215861, 219526, 223228, 226966, 230740, 234551, 238398, 242281, 246201,
        250158, 254152, 258183, 262251, 266356, 270498, 274677, 278894, 283149, 287441, 291771, 296138,
        300544, 304987, 309469, 313989, 318547, 323143, 327778, 332452, 337164, 341914, 346704, 351533,
        356400, 361307, 366253, 371238, 376262, 381326, 386429, 391572, 396755, 401978, 407240, 412543,
        417885, 423268, 428690, 434154, 439657, 445201, 450786, 456411, 462077, 467784, 473531, 479320,
        485150, 491021, 496933, 502886, 508881, 514918, 520996, 527115, 533276, 539479, 545724, 552011,
        558340, 564712, 571125, 577580, 584078, 590619, 597202, 603827, 610496, 617207, 623960, 630757,
        637597, 644480, 651406, 658375, 665387, 672443, 679542, 686685, 693872, 701102, 708376, 715694,
        723055, 730461, 737910, 745404, 752942, 760525, 768151, 775822, 783538, 791298, 799103, 806952,
        814847, 822786, 830770, 838799, 846873, 854993, 863157, 871367, 879622, 887923, 896269, 904661,
        913099, 921582, 930111, 938686, 947307, 955973, 964686, 973445, 982251, 991102, 1000000,
];
