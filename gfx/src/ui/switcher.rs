//! The Alt+Tab switcher (design section 7): a panel of cards, one per window in most recently
//! used order, the selected window's full title under them. Cards are 128 x 96 u (the 2x icon on
//! the content colour, the title under it) while three rows hold them all, else 72 x 72 u
//! (icon and title); past three rows of those the panel scrolls by rows.

use super::art::Icon;
use super::{at, bevel, centre, edges, focus_ring, inset, shadow, Edge, Look, Scale, UiText, Weight};
use crate::canvas::{Canvas, View};
use crate::rect::Rect;

/// A window's card.
#[derive(Clone, Copy, Debug)]
pub struct Card<'t> {
    pub title: &'t [u8],
    pub icon: Icon,
    pub minimised: bool,
    /// The window's thumbnail (M3), made at [`picture_size`]; without it the 2x icon shows.
    pub pic: Option<View<'t>>,
}

const PAD: i32 = 16;
const GAP: i32 = 8;
const ROWS: usize = 3;
/// The title row under the cards (u), with 8 u above and below it.
const TITLE_ROW: i32 = 24;

/// Where the panel and its cards are, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub panel: Rect,
    /// Big cards (128 x 96 u) or small ones (72 x 72 u).
    pub big: bool,
    pub cols: usize,
    /// The first row shown and how many show.
    pub first_row: usize,
    pub rows: usize,
    pub count: usize,
    pub title: Rect,
    s: Scale,
}

impl Layout {
    /// The panel for `count` cards over `work` (the screen above the taskbar), scrolled so that
    /// card `selected` shows. Centred across `work`, its middle at 40% of its height.
    pub fn new(work: Rect, s: Scale, count: usize, selected: usize) -> Layout {
        // widths in u: the screen width at this scale
        let w_u = (work.w as i64 * 100 / s.percent().max(1) as i64) as i32;
        let per_row = |card: i32| (((w_u - 96 + GAP) / (card + GAP)).max(1)) as usize;
        let n = count.max(1);
        let (big, cols) = if n.div_ceil(per_row(128)) <= ROWS { (true, per_row(128)) } else { (false, per_row(72)) };
        let cols = cols.min(n);
        let total_rows = n.div_ceil(cols);
        let rows = total_rows.min(ROWS);
        let sel_row = selected.min(n - 1) / cols;
        let first_row = sel_row.saturating_sub(rows - 1).min(total_rows - rows);
        let (cw, ch) = if big { (128, 96) } else { (72, 72) };
        let pw = 2 * PAD + cols as i32 * cw + (cols as i32 - 1) * GAP;
        let ph = 2 * PAD + rows as i32 * ch + (rows as i32 - 1) * GAP + GAP + TITLE_ROW - GAP;
        let (pw_px, ph_px) = (s.px(pw), s.px(ph));
        let x = centre(work.x, work.w, pw_px);
        let mid = work.y as i64 + work.h as i64 * 40 / 100;
        let y = (mid - ph_px as i64 / 2).max(work.y as i64) as i32;
        let panel = Rect::new(x, y, pw_px, ph_px);
        let grid_h = rows as i32 * ch + (rows as i32 - 1) * GAP;
        let title = s.rect(x, y, PAD, PAD + grid_h + GAP, pw - 2 * PAD, TITLE_ROW);
        Layout { panel, big, cols, first_row, rows, count, title, s }
    }

    fn card_size(&self) -> (i32, i32) {
        if self.big {
            (128, 96)
        } else {
            (72, 72)
        }
    }

    /// Card `i`'s rectangle, if it shows.
    pub fn card(&self, i: usize) -> Option<Rect> {
        if i >= self.count {
            return None;
        }
        let (row, col) = (i / self.cols, i % self.cols);
        if row < self.first_row || row >= self.first_row + self.rows {
            return None;
        }
        let (cw, ch) = self.card_size();
        let (row, col) = ((row - self.first_row) as i32, col as i32);
        Some(self.s.rect(self.panel.x, self.panel.y, PAD + col * (cw + GAP), PAD + row * (ch + GAP), cw, ch))
    }

    /// The card under (`x`, `y`).
    pub fn card_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.count).find(|&i| self.card(i).is_some_and(|r| r.contains(x, y)))
    }

    /// Everything the panel paints, its shadow included.
    pub fn bounds(&self) -> Rect {
        let d = self.s.px(4);
        self.panel.union(&self.panel.translate(d, d))
    }
}

/// The size of a big card's picture in pixels (thumbnails are made at it).
pub fn picture_size(s: Scale) -> (i32, i32) {
    (s.px(112), s.px(56))
}

/// Draws the panel; `selected` is the chosen card.
pub fn draw(c: &mut Canvas, look: &Look, text: &UiText, s: Scale, l: &Layout, cards: &[Card], selected: usize) {
    shadow(c, look, s, l.panel);
    let face = look.switcher.bg;
    c.fill_rect(l.panel, face);
    c.rect_outline(l.panel, s.px(1), look.window_border);
    bevel_edges(c, look, s, inset(l.panel, s.px(1)), face);
    let mut buf = [0u8; 256];
    for (i, card) in cards.iter().enumerate() {
        let Some(r) = l.card(i) else { continue };
        let on = i == selected;
        let pair = if on { look.switcher_selected } else { look.switcher };
        let inner = bevel(c, look, s, r, pair.bg, Some(look.window_border), if on { Edge::Sunken } else { Edge::Raised });
        let _ = inner;
        let caption = caption(card, &mut buf);
        if l.big {
            let pic = s.rect(r.x, r.y, 8, 8, 112, 56);
            c.fill_rect(pic, look.content.bg);
            match &card.pic {
                Some(view) => c.blit(view, Rect::new(0, 0, pic.w, pic.h), pic.x, pic.y),
                None => {
                    let iy = centre(pic.y, pic.h, s.px(32));
                    card.icon.draw(c, look, s, centre(pic.x, pic.w, s.px(32)), iy, 2, card.minimised);
                }
            }
            let line = s.rect(r.x, r.y, 8, 68, 112, 16);
            text.draw_centered(c, Weight::Regular, line, caption, pair.fg);
        } else {
            card.icon.draw(c, look, s, centre(r.x, r.w, s.px(32)), at(r.y, s.px(8)), 2, card.minimised);
            let line = s.rect(r.x, r.y, 4, 48, 64, 16);
            text.draw_centered(c, Weight::Regular, line, caption, pair.fg);
        }
        if on {
            let ring = edges(r.x as i64 - s.px(4) as i64, r.y as i64 - s.px(4) as i64, r.right() + s.px(4) as i64, r.bottom() + s.px(4) as i64);
            focus_ring(c, look, s, ring);
        }
    }
    // the arrows of a scrolled panel: above the cards, and at the end of the title row
    let total_rows = l.count.div_ceil(l.cols.max(1));
    if l.first_row > 0 {
        text.draw_cp437(c, 0x1E, centre(l.panel.x, l.panel.w, s.px(8)), l.panel.y, s.px(8), s.px(16), look.switcher.fg);
    }
    if l.first_row + l.rows < total_rows {
        let x = (l.title.right() - s.px(8) as i64) as i32;
        text.draw_cp437(c, 0x1F, x, centre(l.title.y, l.title.h, s.px(16)), s.px(8), s.px(16), look.switcher.fg);
    }
    if let Some(card) = cards.get(selected) {
        let title = caption(card, &mut buf);
        text.draw_centered(c, Weight::Regular, l.title, title, look.switcher.fg);
    }
}

/// A card's caption: the title, with ` (min)` for a minimised window.
fn caption<'b>(card: &Card, buf: &'b mut [u8; 256]) -> &'b [u8] {
    let suffix: &[u8] = if card.minimised { b" (min)" } else { b"" };
    let n = card.title.len().min(buf.len() - suffix.len());
    buf[..n].copy_from_slice(&card.title[..n]);
    buf[n..n + suffix.len()].copy_from_slice(suffix);
    &buf[..n + suffix.len()]
}

/// The light and dark 1 u edges just inside an outline.
fn bevel_edges(c: &mut Canvas, look: &Look, s: Scale, e: Rect, face: u32) {
    let t = s.px(1);
    c.fill_rect(Rect::new(e.x, e.y, e.w, t), look.hi(face));
    c.fill_rect(Rect::new(e.x, e.y, t, e.h), look.hi(face));
    c.fill_rect(edges(e.x as i64, e.bottom() - t as i64, e.right(), e.bottom()), look.lo(face));
    c.fill_rect(edges(e.right() - t as i64, e.y as i64, e.right(), e.bottom()), look.lo(face));
}
