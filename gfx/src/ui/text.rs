//! Chrome text: the UI font on a line box, with measured widths, cutting with `...`, and the two
//! fallbacks of the design (section 1.4):
//! 1. a character the UI font lacks is drawn from the 8x16 font, stretched to a cell of half the
//!    line box's height by the line box;
//! 2. without the UI font, all text is the 8x16 font in cells of the display's size (8 x 16 u),
//!    bold by a second strike 1 u to the right.
//!
//! At 100% the UI font is 12 px on a 16 px line box; at scale `S` it is `round(12 x S)` px on a
//! `round(16 x S)` px box. Scales whose size has no strike use the largest strike below it.
//! The caps are centred in the line box: baseline = box top + ceil((line + cap height) / 2).

use super::Scale;
use crate::canvas::Canvas;
use crate::rect::Rect;
use crate::text::{glyph, Font};
use crate::uifont::{Strike, UiFont};

/// The two faces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    Regular,
    Bold,
}

/// How much of a text fits a width: the first `len` bytes, followed by `...` when `dots`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fit {
    pub len: usize,
    pub dots: bool,
    /// The width in pixels of what is drawn (the bytes and the dots).
    pub width: i32,
}

const DOTS: &[u8] = b"...";

/// The chrome's text at one scale.
#[derive(Clone, Copy, Debug)]
pub struct UiText<'a> {
    regular: Option<Strike<'a>>,
    bold: Option<Strike<'a>>,
    bios: Option<Font<'a>>,
    /// The line box height, and the width of a fallback cell, in pixels.
    line: i32,
    cell_w: i32,
    /// 1 u: the offset of the second strike of fake bold.
    step: i32,
}

impl<'a> UiText<'a> {
    /// The UI font at `scale` (fallback 1 from `bios` for characters it lacks). Without a usable
    /// regular strike this is [`UiText::fallback`].
    pub fn new(font: Option<&UiFont<'a>>, bios: Option<Font<'a>>, scale: Scale) -> UiText<'a> {
        let px = scale.px(12);
        let regular = font.and_then(|f| f.strike_for(px, false));
        let bold = regular.and_then(|_| font.and_then(|f| f.strike_for(px, true)));
        UiText { regular, bold, ..Self::fallback(bios, scale) }
    }

    /// Fallback 2: everything in the 8x16 font at the display's cell size.
    pub fn fallback(bios: Option<Font<'a>>, scale: Scale) -> UiText<'a> {
        UiText { regular: None, bold: None, bios, line: scale.px(16), cell_w: scale.px(8), step: scale.px(1).max(1) }
    }

    /// Whether the UI font is in use (false in fallback 2).
    pub fn has_ui_font(&self) -> bool {
        self.regular.is_some()
    }

    /// The line box height in pixels.
    pub fn line(&self) -> i32 {
        self.line
    }

    /// The baseline of a line box whose top is `top` (regular face): the caps are centred in the
    /// box; in the 8x16 fallback it is 13/16 of the box down.
    pub fn baseline(&self, top: i32) -> i32 {
        let off = match self.regular {
            Some(s) => (self.line as i64 + s.cap_height() as i64 + 1) / 2,
            None => self.line as i64 * 13 / 16,
        };
        (top as i64 + off).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }

    /// The strike used for a weight, and whether it must be made bold by a second strike.
    fn strike(&self, weight: Weight) -> Option<(Strike<'a>, bool)> {
        let regular = self.regular?;
        Some(match (weight, self.bold) {
            (Weight::Bold, Some(b)) => (b, false),
            (Weight::Bold, None) => (regular, true),
            (Weight::Regular, _) => (regular, false),
        })
    }

    /// The advance of one byte.
    fn advance(&self, strike: Option<Strike<'a>>, ch: u8) -> i32 {
        strike.and_then(|s| s.glyph(ch)).map_or(self.cell_w, |g| g.advance)
    }

    /// The width of `text` in pixels.
    pub fn width(&self, weight: Weight, text: &[u8]) -> i32 {
        let strike = self.strike(weight).map(|(s, _)| s);
        let w: i64 = text.iter().map(|&c| self.advance(strike, c) as i64).sum();
        w.min(i32::MAX as i64) as i32
    }

    /// How much of `text` fits in `max` pixels: all of it, or the longest start that fits with
    /// `...` after it (spaces before the dots dropped), or nothing if not even `...` fits.
    pub fn fit(&self, weight: Weight, text: &[u8], max: i32) -> Fit {
        let full = self.width(weight, text);
        if full <= max {
            return Fit { len: text.len(), dots: false, width: full };
        }
        let dots = self.width(weight, DOTS);
        if dots > max {
            return Fit { len: 0, dots: false, width: 0 };
        }
        let strike = self.strike(weight).map(|(s, _)| s);
        let (mut len, mut w) = (0usize, 0i64);
        for &c in text {
            let a = self.advance(strike, c) as i64;
            if w + a + dots as i64 > max as i64 {
                break;
            }
            w += a;
            len += 1;
        }
        while len > 0 && text[len - 1] == b' ' {
            len -= 1;
        }
        let width = self.width(weight, &text[..len]) + dots;
        Fit { len, dots: true, width }
    }

    /// Draws `text` with its line box's top-left corner at `x`, `top`; returns its width.
    pub fn draw(&self, c: &mut Canvas, weight: Weight, x: i32, top: i32, text: &[u8], fg: u32) -> i32 {
        let mut pen = x as i64;
        match self.strike(weight) {
            Some((s, fake_bold)) => {
                let baseline = top as i64 + (self.line as i64 + s.cap_height() as i64 + 1) / 2;
                for &ch in text {
                    if pen >= c.width() as i64 {
                        break;
                    }
                    let adv = s.draw_glyph(c, ch, pen, baseline, fg);
                    if adv > 0 {
                        if fake_bold {
                            s.draw_glyph(c, ch, pen + self.step as i64, baseline, fg);
                        }
                        pen += adv as i64;
                    } else {
                        self.cell(c, ch, pen, top, fg, fake_bold);
                        pen += self.cell_w as i64;
                    }
                }
            }
            None => {
                for &ch in text {
                    if pen >= c.width() as i64 {
                        break;
                    }
                    self.cell(c, ch, pen, top, fg, weight == Weight::Bold);
                    pen += self.cell_w as i64;
                }
            }
        }
        (pen - x as i64).min(i32::MAX as i64) as i32
    }

    /// One 8x16 glyph in a fallback cell (twice when bold).
    fn cell(&self, c: &mut Canvas, ch: u8, x: i64, top: i32, fg: u32, bold: bool) {
        let Some(font) = self.bios else { return };
        let x = x.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        glyph(c, &font, ch, x, top, self.cell_w, self.line, fg, None);
        if bold {
            glyph(c, &font, ch, x.saturating_add(self.step), top, self.cell_w, self.line, fg, None);
        }
    }

    /// Draws byte `ch` of the 8x16 font (CP437) stretched to a `w` x `h` pixel cell at `x`, `y`,
    /// transparent (nothing without the 8x16 font). For arrows and marks in menus.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_cp437(&self, c: &mut Canvas, ch: u8, x: i32, y: i32, w: i32, h: i32, fg: u32) {
        if let Some(font) = self.bios {
            glyph(c, &font, ch, x, y, w, h, fg, None);
        }
    }

    /// Draws as much of `text` as fits in `max` pixels from `x` (cut with `...`); returns the
    /// width drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_fit(&self, c: &mut Canvas, weight: Weight, x: i32, top: i32, max: i32, text: &[u8], fg: u32) -> i32 {
        let fit = self.fit(weight, text, max);
        let w = self.draw(c, weight, x, top, &text[..fit.len], fg);
        if fit.dots {
            self.draw(c, weight, x.saturating_add(w), top, DOTS, fg);
        }
        fit.width
    }

    /// Draws `text` cut to `rect`'s width, centred in it both ways (the line box centred
    /// vertically, rounded up).
    pub fn draw_centered(&self, c: &mut Canvas, weight: Weight, rect: Rect, text: &[u8], fg: u32) -> i32 {
        let fit = self.fit(weight, text, rect.w);
        let x = rect.x as i64 + (rect.w as i64 - fit.width as i64) / 2;
        let top = rect.y as i64 + (rect.h as i64 - self.line as i64) / 2;
        let (x, top) = (x.clamp(i32::MIN as i64, i32::MAX as i64) as i32, top.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        let w = self.draw(c, weight, x, top, &text[..fit.len], fg);
        if fit.dots {
            self.draw(c, weight, x.saturating_add(w), top, DOTS, fg);
        }
        fit.width
    }
}
