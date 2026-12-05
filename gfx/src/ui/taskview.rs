//! The Task View (design section 6): the work area dimmed, a strip of desktop thumbnails on top
//! (the current one marked, a "+ New desktop" tile while there are fewer than eight), a divider,
//! and a grid of cards for the windows of the chosen desktop. [`Layout`] is pure, so the kernel's
//! hit tests, key handling and self-tests use the same rectangles as drawing.
//!
//! Measures are the design's, in u (see [`Scale`]): tiles 48 to 128 u wide with the screen's
//! shape, 16 u gaps, labels on `switcher` chips 24 u tall; cards 56 to 320 u wide with a screen
//! shaped picture and a 24 u caption chip, 32 u side margins. Where the strip or the grid does
//! not fit, the strip gets arrows and the grid scrolls by rows.

use super::art::{self, Icon};
use super::{at, centre, darken_rect, edges, focus_ring, Look, Scale, UiText, Weight};
use crate::canvas::{Canvas, View};
use crate::rect::Rect;

/// The most desktops there can be.
pub const MAX_DESKTOPS: usize = 8;
/// How much the screen behind is darkened (of 256).
pub const DIM: u32 = 160;

/// The 1 u outline of the tiles, the cards' pictures and the windows drawn on the tiles:
/// `window.border` lightened halfway to the palette's white. The view lies on the desktop dimmed
/// by [`DIM`], which is black without a wallpaper picture, and `window.border` is black in most
/// presets: drawn as it is, an empty desktop's tile and the card of a dark window had no edge.
pub fn outline(look: &Look) -> u32 {
    look.lighten(look.window_border, 128)
}

const STRIP_Y: i32 = 16;
const STRIP_SIDE: i32 = 16;
const GAP: i32 = 16;
const CHIP: i32 = 24;
const TILE_MIN: i32 = 48;
const TILE_MAX: i32 = 128;
const CARD_MIN: i32 = 56;
const CARD_MAX: i32 = 320;
const MARGIN: i32 = 32;
const ARROW: i32 = 16;

/// What the layout needs to know.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Params {
    /// The screen's size, for the shape of tiles and pictures.
    pub screen: (i32, i32),
    /// How many desktops there are (1 to 8) and windows on the chosen one.
    pub desktops: usize,
    pub windows: usize,
    /// The first tile and the first grid row shown (clamped; use [`Layout::first_tile_showing`]
    /// and [`Layout::first_row_showing`] to keep a chosen one in view).
    pub first_tile: usize,
    pub first_row: usize,
}

/// Where everything is, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    /// The area the Task View covers: the screen above the taskbar.
    pub work: Rect,
    s: Scale,
    pub desktops: usize,
    /// Tiles in the strip: the desktops, plus the New tile while there are fewer than eight.
    pub tiles: usize,
    pub first_tile: usize,
    pub shown_tiles: usize,
    tile_w: i32,
    tile_h: i32,
    strip_x: i32,
    pub back: Option<Rect>,
    pub forward: Option<Rect>,
    pub divider: Rect,
    /// The grid's area (cards lie inside it).
    pub grid: Rect,
    pub count: usize,
    pub cols: usize,
    pub rows: usize,
    pub first_row: usize,
    pub shown_rows: usize,
    card_w: i32,
    pic_h: i32,
    grid_x: i32,
    grid_y: i32,
    /// The grid's height in u.
    grid_h: i32,
    w_u: i32,
}

fn ceil_div(a: usize, b: usize) -> usize {
    a.div_ceil(b.max(1))
}

impl Layout {
    pub fn new(work: Rect, s: Scale, p: Params) -> Layout {
        let pct = s.percent().max(1) as i64;
        let to_u = |px: i32| ((px.max(0) as i64 * 100) / pct).min(i32::MAX as i64 / 4) as i32;
        let (w_u, h_u) = (to_u(work.w), to_u(work.h));
        let (sw, sh) = (p.screen.0.max(1) as i64, p.screen.1.max(1) as i64);
        let shape = |w: i32| ((w as i64 * sh / sw) as i32).max(1);
        let desktops = p.desktops.clamp(1, MAX_DESKTOPS);
        let tiles = desktops + (desktops < MAX_DESKTOPS) as usize;
        let k = tiles as i32;

        // the strip
        let tile_w = ((w_u - 2 * STRIP_SIDE - GAP * (k - 1)) / k).clamp(TILE_MIN, TILE_MAX);
        let tile_h = shape(tile_w);
        let all = k * tile_w + GAP * (k - 1);
        let (shown_tiles, scrolls) = if all + 2 * STRIP_SIDE <= w_u {
            (tiles, false)
        } else {
            let room = w_u - 2 * STRIP_SIDE - 2 * (ARROW + 8);
            ((((room + GAP) / (tile_w + GAP)).max(1) as usize).min(tiles), true)
        };
        let first_tile = if scrolls { p.first_tile.min(tiles - shown_tiles) } else { 0 };
        let row_w = shown_tiles as i32 * tile_w + GAP * (shown_tiles as i32 - 1);
        let strip_x = (w_u - row_w) / 2;
        let (back, forward) = if scrolls {
            (
                Some(s.rect(work.x, work.y, strip_x - 8 - ARROW, STRIP_Y, ARROW, tile_h)),
                Some(s.rect(work.x, work.y, strip_x + row_w + 8, STRIP_Y, ARROW, tile_h)),
            )
        } else {
            (None, None)
        };

        // the divider and the grid
        let divider_y = STRIP_Y + tile_h + 8 + CHIP + 16;
        let divider = s.rect(work.x, work.y, STRIP_SIDE, divider_y, (w_u - 2 * STRIP_SIDE).max(0), 1);
        let grid_y = divider_y + 16;
        let grid_h = (h_u - 16 - grid_y).max(0);
        let grid_w = (w_u - 2 * MARGIN).max(0);
        let n = p.windows;
        let card_w_of = |c: i32| ((grid_w - GAP * (c - 1)) / c).clamp(CARD_MIN, CARD_MAX);
        let card_h_of = |c: i32| shape(card_w_of(c)) + CHIP;
        let cols_max = ((grid_w + GAP) / (CARD_MIN + GAP)).max(1);
        let rows_for = |c: i32| ceil_div(n, c as usize) as i32;
        let cols = (1..=cols_max)
            .find(|&c| {
                let rows = rows_for(c);
                rows * card_h_of(c) + (rows - 1).max(0) * GAP <= grid_h
            })
            .unwrap_or(cols_max);
        let card_w = card_w_of(cols);
        let card_h = card_h_of(cols);
        let rows = ceil_div(n, cols as usize);
        let fit_rows = (((grid_h + GAP) / (card_h + GAP)).max(1) as usize).min(rows.max(1));
        let first_row = p.first_row.min(rows.saturating_sub(fit_rows));
        let used = (cols as usize).min(n.max(1)) as i32;
        let block = used * card_w + GAP * (used - 1);
        let grid_x = (w_u - block) / 2;
        let grid = s.rect(work.x, work.y, MARGIN, grid_y, grid_w, grid_h);
        Layout {
            work,
            s,
            desktops,
            tiles,
            first_tile,
            shown_tiles,
            tile_w,
            tile_h,
            strip_x,
            back,
            forward,
            divider,
            grid,
            count: n,
            cols: cols as usize,
            rows,
            first_row,
            shown_rows: fit_rows,
            card_w,
            pic_h: card_h - CHIP,
            grid_x,
            grid_y,
            grid_h,
            w_u,
        }
    }

    /// The first tile to show so that tile `i` is in view, starting from the current one.
    pub fn first_tile_showing(&self, i: usize) -> usize {
        if i < self.first_tile {
            i
        } else if i >= self.first_tile + self.shown_tiles {
            i + 1 - self.shown_tiles
        } else {
            self.first_tile
        }
    }

    /// The first row to show so that card `i` is in view, starting from the current one.
    pub fn first_row_showing(&self, i: usize) -> usize {
        let row = i / self.cols.max(1);
        if row < self.first_row {
            row
        } else if row >= self.first_row + self.shown_rows {
            row + 1 - self.shown_rows
        } else {
            self.first_row
        }
    }

    /// A tile's picture size in pixels (the thumbnails are made at it).
    pub fn tile_size(&self) -> (i32, i32) {
        let r = self.s.rect(0, 0, 0, 0, self.tile_w, self.tile_h);
        (r.w, r.h)
    }

    /// A card's picture size in pixels.
    pub fn picture_size(&self) -> (i32, i32) {
        let r = self.s.rect(0, 0, 0, 0, self.card_w, self.pic_h);
        (r.w, r.h)
    }

    /// Tile `i` (the desktops, then New), if it shows.
    pub fn tile(&self, i: usize) -> Option<Rect> {
        if i >= self.tiles || i < self.first_tile || i >= self.first_tile + self.shown_tiles {
            return None;
        }
        let x = self.strip_x + (i - self.first_tile) as i32 * (self.tile_w + GAP);
        Some(self.s.rect(self.work.x, self.work.y, x, STRIP_Y, self.tile_w, self.tile_h))
    }

    /// The most room tile `i`'s chip may take: 24 u tall, 8 u under the tile, the tile's width
    /// plus 16 u (at least 64 u), centred on it.
    pub fn tile_chip(&self, i: usize) -> Option<Rect> {
        let t = self.tile(i)?;
        let w = self.s.px((self.tile_w + 16).max(64));
        Some(Rect::new(centre(t.x, t.w, w), (t.bottom() + self.s.px(8) as i64) as i32, w, self.s.px(CHIP)))
    }

    /// The tile under (`x`, `y`): its chip counts.
    pub fn tile_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.tiles).find(|&i| self.tile(i).is_some_and(|r| r.contains(x, y)) || self.tile_chip(i).is_some_and(|r| r.contains(x, y)))
    }

    fn card_rect(&self, i: usize, h_u: i32) -> Option<Rect> {
        if i >= self.count {
            return None;
        }
        let (row, col) = (i / self.cols, (i % self.cols) as i32);
        if row < self.first_row || row >= self.first_row + self.shown_rows {
            return None;
        }
        let x = self.grid_x + col * (self.card_w + GAP);
        let y = self.grid_y + (row - self.first_row) as i32 * (self.pic_h + CHIP + GAP);
        Some(self.s.rect(self.work.x, self.work.y, x, y, self.card_w, h_u))
    }

    /// Card `i`, picture and caption together, if it shows.
    pub fn card(&self, i: usize) -> Option<Rect> {
        self.card_rect(i, self.pic_h + CHIP)
    }

    /// Card `i`'s picture.
    pub fn picture(&self, i: usize) -> Option<Rect> {
        self.card_rect(i, self.pic_h)
    }

    /// Card `i`'s caption chip: under the picture, 16 u narrower than the card.
    pub fn caption(&self, i: usize) -> Option<Rect> {
        let p = self.picture(i)?;
        let w = self.s.px(self.card_w - 16);
        Some(Rect::new(centre(p.x, p.w, w), p.bottom() as i32, w, self.s.px(CHIP)))
    }

    /// Card `i`'s close button: 20 x 20 u at the picture's top right, 4 u in.
    pub fn close(&self, i: usize) -> Option<Rect> {
        let p = self.picture(i)?;
        let (w, margin) = (self.s.px(20), self.s.px(4));
        Some(Rect::new((p.right() - margin as i64 - w as i64) as i32, p.y + margin, w, w))
    }

    /// The card under (`x`, `y`).
    pub fn card_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.count).find(|&i| self.card(i).is_some_and(|r| r.contains(x, y)))
    }

    /// The two chips of an empty desktop: the text and, 8 u below, the hint.
    pub fn empty_chips(&self) -> (Rect, Rect) {
        let top = self.grid_y + (self.grid_h - (2 * CHIP + 8)).max(0) / 2;
        let w = (self.w_u - 2 * MARGIN).max(0);
        (self.s.rect(self.work.x, self.work.y, MARGIN, top, w, CHIP), self.s.rect(self.work.x, self.work.y, MARGIN, top + CHIP + 8, w, CHIP))
    }
}

/// A desktop's tile.
#[derive(Clone, Copy, Debug)]
pub struct TileView<'t> {
    /// `Desktop 3`, and what shows when that does not fit (`3`).
    pub label: &'t [u8],
    pub short: &'t [u8],
    /// The desktop the user is on (its chip is `switcher.selected`).
    pub current: bool,
    /// The desktop whose windows the grid shows (an accent outline).
    pub viewed: bool,
    /// The strip has the keyboard focus here (the focus ring).
    pub focused: bool,
    /// A window dragged over it would land here.
    pub drop: bool,
    /// How many windows it has (a count chip when above 0).
    pub count: usize,
    /// The wallpaper at [`Layout::tile_size`] (made by the caller), else the palette's black.
    pub wall: Option<View<'t>>,
    /// Its windows, bottom to top, drawn as flat rectangles (the desktop in miniature).
    pub windows: &'t [TileWin],
}

/// A window on a desktop's tile: where it is on the screen, and whether it is the focused one.
#[derive(Clone, Copy, Debug)]
pub struct TileWin {
    pub rect: Rect,
    pub active: bool,
    /// Its title bar's height in screen pixels.
    pub bar: i32,
}

/// A window's card.
#[derive(Clone, Copy, Debug)]
pub struct CardView<'t> {
    pub title: &'t [u8],
    pub icon: Icon,
    pub minimised: bool,
    /// The thumbnail, made at [`Layout::picture_size`]; without it a placeholder is drawn.
    pub pic: Option<View<'t>>,
    pub selected: bool,
    /// The close button shows (hover or focus), and the pointer is over it.
    pub close: bool,
    pub close_hover: bool,
    /// The card is being dragged: it is drawn dimmed.
    pub lifted: bool,
}

/// What the Task View shows.
#[derive(Clone, Copy, Debug)]
pub struct Content<'t> {
    /// The screen's size, which the windows of the tiles are scaled from.
    pub screen: (i32, i32),
    pub tiles: &'t [TileView<'t>],
    pub new_focused: bool,
    pub new_drop: bool,
    pub cards: &'t [CardView<'t>],
}

const NEW_LABEL: &[u8] = b"New desktop";
const NEW_SHORT: &[u8] = b"New";
const EMPTY_TEXT: &[u8] = b"No windows on this desktop";
const EMPTY_HINT: &[u8] = b"Enter go there  Alt+N new  Esc close";

fn expand(r: Rect, d: i32) -> Rect {
    edges(r.x as i64 - d as i64, r.y as i64 - d as i64, r.right() + d as i64, r.bottom() + d as i64)
}

/// A label on a `switcher` chip: `area` is the most room; the chip is as wide as the text needs
/// (+ 16 u) and centred in it, the text cut with `...` if even that is too much.
fn chip(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, area: Rect, label: &[u8], selected: bool) {
    let pair = if selected { look.switcher_selected } else { look.switcher };
    let w = (text.width(Weight::Regular, label) as i64 + s.px(16) as i64).min(area.w as i64).max(0) as i32;
    let r = Rect::new(centre(area.x, area.w, w), area.y, w, area.h);
    c.fill_rect(r, pair.bg);
    let top = centre(r.y, r.h, text.line());
    text.draw_fit(c, Weight::Regular, at(r.x, s.px(8)), top, r.w - s.px(16), label, pair.fg);
}

/// The windows of a desktop as flat rectangles on its tile `r`.
fn miniature(c: &mut Canvas, look: &Look, s: Scale, r: Rect, screen: (i32, i32), windows: &[TileWin]) {
    let (sw, sh) = (screen.0.max(1) as i64, screen.1.max(1) as i64);
    let sx = |v: i64| (r.x as i64 + v * r.w as i64 / sw).clamp(i32::MIN as i64, i32::MAX as i64);
    let sy = |v: i64| (r.y as i64 + v * r.h as i64 / sh).clamp(i32::MIN as i64, i32::MAX as i64);
    for w in windows {
        let b = edges(sx(w.rect.x as i64), sy(w.rect.y as i64), sx(w.rect.right()), sy(w.rect.bottom())).intersect(&r);
        if b.is_empty() {
            continue;
        }
        c.fill_rect(b, look.shell.bg);
        let bar = ((w.bar as i64 * r.h as i64 / sh) as i32).max(s.px(1));
        c.fill_rect(Rect::new(b.x, b.y, b.w, bar.min(b.h)), if w.active { look.window_active.bg } else { look.window_inactive.bg });
        if b.w > s.px(6) && b.h > s.px(6) {
            c.rect_outline(b, s.px(1), outline(look));
        }
    }
}

fn dashed(c: &mut Canvas, s: Scale, r: Rect, rgb: u32) {
    let (on, t) = (s.px(4).max(1), s.px(1).max(1));
    let mut x = r.x;
    while (x as i64) < r.right() {
        let w = on.min((r.right() - x as i64) as i32);
        c.fill_rect(Rect::new(x, r.y, w, t), rgb);
        c.fill_rect(Rect::new(x, (r.bottom() - t as i64) as i32, w, t), rgb);
        x = x.saturating_add(2 * on);
    }
    let mut y = r.y;
    while (y as i64) < r.bottom() {
        let h = on.min((r.bottom() - y as i64) as i32);
        c.fill_rect(Rect::new(r.x, y, t, h), rgb);
        c.fill_rect(Rect::new((r.right() - t as i64) as i32, y, t, h), rgb);
        y = y.saturating_add(2 * on);
    }
}

/// Draws the Task View: the dimmed work area, the strip, the divider and the grid.
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, l: &Layout, v: &Content) {
    darken_rect(c, look, l.work, DIM);
    let mut digits = [0u8; 20];

    for (i, t) in v.tiles.iter().enumerate() {
        let Some(r) = l.tile(i) else { continue };
        match &t.wall {
            Some(pic) => c.blit(pic, Rect::new(0, 0, r.w, r.h), r.x, r.y),
            None => c.fill_rect(r, look.black),
        }
        miniature(c, look, s, r, v.screen, t.windows);
        c.rect_outline(r, s.px(1), outline(look));
        if t.viewed {
            c.rect_outline(r, s.px(2), look.accent);
        }
        if t.drop {
            focus_ring(c, look, s, expand(r, s.px(4)));
        }
        if t.focused {
            focus_ring(c, look, s, expand(r, s.px(4)));
        }
        if t.count > 0 {
            let n = number(t.count, &mut digits);
            let (w, h) = ((text.width(Weight::Regular, n) + s.px(8)).max(s.px(16)), s.px(16));
            let b = Rect::new((r.right() - w as i64 - s.px(4) as i64) as i32, (r.bottom() - h as i64 - s.px(4) as i64) as i32, w, h);
            c.fill_rect(b, look.menu.bg);
            text.draw_centered(c, Weight::Regular, b, n, look.menu.fg);
        }
        if let Some(area) = l.tile_chip(i) {
            let fits = text.width(Weight::Regular, t.label) as i64 + s.px(16) as i64 <= area.w as i64;
            chip(c, look, text, s, area, if fits { t.label } else { t.short }, t.current);
        }
    }
    let new = l.desktops;
    if new < l.tiles {
        if let Some(r) = l.tile(new) {
            dashed(c, s, r, look.switcher.bg);
            let (px, py) = art::centered(r, s, 16, 16);
            let (bar, len) = (s.px(4), s.px(16));
            c.fill_rect(Rect::new(px, py + (len - bar) / 2, len, bar), look.switcher.bg);
            c.fill_rect(Rect::new(px + (len - bar) / 2, py, bar, len), look.switcher.bg);
            if v.new_drop || v.new_focused {
                focus_ring(c, look, s, expand(r, s.px(4)));
            }
            if let Some(area) = l.tile_chip(new) {
                let fits = text.width(Weight::Regular, NEW_LABEL) as i64 + s.px(16) as i64 <= area.w as i64;
                chip(c, look, text, s, area, if fits { NEW_LABEL } else { NEW_SHORT }, false);
            }
        }
    }
    for (r, glyph) in [(l.back, 0x11u8), (l.forward, 0x10u8)] {
        if let Some(r) = r {
            c.fill_rect(r, look.switcher.bg);
            text.draw_cp437(c, glyph, centre(r.x, r.w, s.px(8)), centre(r.y, r.h, s.px(16)), s.px(8), s.px(16), look.switcher.fg);
        }
    }
    c.fill_rect(l.divider, look.switcher.bg);

    if l.count == 0 {
        let (a, b) = l.empty_chips();
        chip(c, look, text, s, a, EMPTY_TEXT, false);
        chip(c, look, text, s, b, EMPTY_HINT, false);
        return;
    }
    let mut buf = [0u8; 256];
    for (i, card) in v.cards.iter().enumerate() {
        let (Some(r), Some(pic), Some(cap)) = (l.card(i), l.picture(i), l.caption(i)) else { continue };
        match &card.pic {
            Some(view) => c.blit(view, Rect::new(0, 0, pic.w, pic.h), pic.x, pic.y),
            None => {
                c.fill_rect(pic, look.window.bg);
                let bar = Rect::new(pic.x, pic.y, pic.w, s.px(8).min(pic.h));
                c.fill_rect(bar, if card.selected { look.window_active.bg } else { look.window_inactive.bg });
                let (ix, iy) = art::centered(pic, s, 32, 32);
                card.icon.draw(c, look, s, ix, iy, 2, card.minimised);
            }
        }
        if card.lifted {
            darken_rect(c, look, pic, 112);
        }
        c.rect_outline(pic, s.px(1), outline(look));
        if card.selected {
            focus_ring(c, look, s, expand(r, s.px(4)));
        }
        let pair = if card.selected { look.switcher_selected } else { look.switcher };
        c.fill_rect(cap, pair.bg);
        card.icon.draw(c, look, s, at(cap.x, s.px(8)), centre(cap.y, cap.h, s.px(16)), 1, card.minimised);
        let title = caption(card.title, card.minimised, &mut buf);
        let top = centre(cap.y, cap.h, text.line());
        text.draw_fit(c, Weight::Regular, at(cap.x, s.px(32)), top, cap.w - s.px(40), title, pair.fg);
        if card.close {
            if let Some(b) = l.close(i) {
                let bg = if card.close_hover { look.hover(look.button_close.bg) } else { look.button_close.bg };
                c.fill_rect(b, bg);
                let (gx, gy) = art::centered(b, s, 10, 10);
                art::draw_glyph(c, look, s, &art::CLOSE, gx, gy, look.button_close.fg);
            }
        }
    }
    // the arrows of a scrolled grid: at the right edge of its first and last rows
    if l.first_row > 0 {
        text.draw_cp437(c, 0x1E, (l.grid.right() - s.px(8) as i64) as i32, l.grid.y, s.px(8), s.px(16), look.switcher.fg);
    }
    if l.first_row + l.shown_rows < l.rows {
        text.draw_cp437(c, 0x1F, (l.grid.right() - s.px(8) as i64) as i32, (l.grid.bottom() - s.px(16) as i64) as i32, s.px(8), s.px(16), look.switcher.fg);
    }
}

/// A card's caption: the title, with ` (min)` for a minimised window.
fn caption<'b>(title: &[u8], minimised: bool, buf: &'b mut [u8; 256]) -> &'b [u8] {
    let suffix: &[u8] = if minimised { b" (min)" } else { b"" };
    let n = title.len().min(buf.len() - suffix.len());
    buf[..n].copy_from_slice(&title[..n]);
    buf[n..n + suffix.len()].copy_from_slice(suffix);
    &buf[..n + suffix.len()]
}

/// `n` in decimal.
fn number(mut n: usize, buf: &mut [u8; 20]) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &buf[i..]
}
