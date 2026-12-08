//! Rectangles and the damage list.

/// A rectangle of pixels: `x`, `y` is the top-left corner, `w` and `h` the size. It is empty when
/// `w <= 0` or `h <= 0` (whatever `x` and `y` are). Edges are exclusive on the right and bottom.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// The canonical empty rectangle.
    pub const EMPTY: Rect = Rect { x: 0, y: 0, w: 0, h: 0 };

    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// A rectangle from edges in `i64`, clamped to what `i32` can hold (empty if the edges cross).
    pub(crate) fn from_edges(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
        if x1 <= x0 || y1 <= y0 {
            return Rect::EMPTY;
        }
        Rect {
            x: x0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            y: y0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            w: (x1 - x0).min(i32::MAX as i64) as i32,
            h: (y1 - y0).min(i32::MAX as i64) as i32,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// The first column right of the rectangle (`x + w`, exact).
    pub const fn right(&self) -> i64 {
        self.x as i64 + self.w as i64
    }

    /// The first row below the rectangle (`y + h`, exact).
    pub const fn bottom(&self) -> i64 {
        self.y as i64 + self.h as i64
    }

    /// The overlap of two rectangles, `Rect::EMPTY` if they share no pixel. The result always fits.
    pub fn intersect(&self, other: &Rect) -> Rect {
        if self.is_empty() || other.is_empty() {
            return Rect::EMPTY;
        }
        Rect::from_edges(
            self.x.max(other.x) as i64,
            self.y.max(other.y) as i64,
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        )
    }

    /// The bounding box of two rectangles. An empty one is ignored (the union with an empty
    /// rectangle is the other one; two empty ones give `Rect::EMPTY`). If the box is wider or
    /// taller than `i32::MAX` (only possible near the extremes of `i32`) its size saturates.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return if other.is_empty() { Rect::EMPTY } else { *other };
        }
        if other.is_empty() {
            return *self;
        }
        Rect::from_edges(
            self.x.min(other.x) as i64,
            self.y.min(other.y) as i64,
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    /// Whether the pixel at `x`, `y` is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        !self.is_empty() && x >= self.x && y >= self.y && (x as i64) < self.right() && (y as i64) < self.bottom()
    }

    /// Whether every pixel of `other` is inside `self`. An empty rectangle is inside everything.
    pub fn contains_rect(&self, other: &Rect) -> bool {
        if other.is_empty() {
            return true;
        }
        !self.is_empty()
            && other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// Whether the two share at least one pixel.
    pub fn overlaps(&self, other: &Rect) -> bool {
        !self.intersect(other).is_empty()
    }

    /// The rectangle moved by `dx`, `dy`. The corner saturates at the `i32` limits.
    pub fn translate(&self, dx: i32, dy: i32) -> Rect {
        Rect { x: self.x.saturating_add(dx), y: self.y.saturating_add(dy), w: self.w, h: self.h }
    }

    /// The number of pixels (0 when empty).
    pub fn area(&self) -> u64 {
        if self.is_empty() {
            0
        } else {
            self.w as u64 * self.h as u64
        }
    }
}

/// The most rectangles a [`Damage`] list holds.
pub const DAMAGE_CAP: usize = 32;

/// Two rectangles are merged when their bounding box has at most this many more pixels than the
/// two rectangles together (see [`Damage::add`]).
pub const MERGE_SLACK: u64 = 512;

/// The areas of the screen that changed, for a compositor: at most [`DAMAGE_CAP`] rectangles in a
/// fixed array (no allocation).
///
/// **Merge rule:** `add` merges the new rectangle with a listed one when the bounding box of the
/// two has at most `area(a) + area(b) + MERGE_SLACK` pixels. That is the case when one contains
/// the other, when they are side by side (touching) with equal extent, and when the gap or the
/// non-overlap is small; two long rectangles that cross like a plus sign are not merged, because
/// their box would repaint far more than they cover. It repeats until nothing merges any more.
/// If the list is full (32) and the new rectangle does not merge, it is merged with the listed
/// rectangle whose bounding box with it grows the least (and that box may merge on), so a
/// scatter of small changes never turns into a repaint of the whole screen.
///
/// **Invariant:** every pixel of every added rectangle is covered by some rectangle of the list
/// (until `clear`, and after `clip` within the clip area). Listed rectangles may overlap.
#[derive(Clone, Copy, Debug)]
pub struct Damage {
    rects: [Rect; DAMAGE_CAP],
    len: usize,
}

impl Default for Damage {
    fn default() -> Self {
        Damage::new()
    }
}

impl Damage {
    pub const fn new() -> Damage {
        Damage { rects: [Rect::EMPTY; DAMAGE_CAP], len: 0 }
    }

    fn mergeable(a: &Rect, b: &Rect) -> bool {
        a.union(b).area() <= a.area() + b.area() + MERGE_SLACK
    }

    /// Adds a rectangle (empty ones are ignored).
    pub fn add(&mut self, r: Rect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;
        loop {
            let mut merged = false;
            let mut i = 0;
            while i < self.len {
                if Self::mergeable(&self.rects[i], &r) {
                    r = r.union(&self.rects[i]);
                    self.len -= 1;
                    self.rects[i] = self.rects[self.len];
                    merged = true;
                } else {
                    i += 1;
                }
            }
            if !merged {
                break;
            }
        }
        if self.len < DAMAGE_CAP {
            self.rects[self.len] = r;
            self.len += 1;
        } else {
            let grows = |q: &Rect| q.union(&r).area() - q.area();
            let (i, _) = self.rects.iter().enumerate().min_by_key(|(_, q)| grows(q)).expect("a full list");
            let merged = self.rects[i].union(&r);
            self.len -= 1;
            self.rects[i] = self.rects[self.len];
            self.add(merged);
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn as_slice(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    pub fn iter(&self) -> core::slice::Iter<'_, Rect> {
        self.as_slice().iter()
    }

    /// The bounding box of the whole list (`Rect::EMPTY` if it is empty).
    pub fn bounds(&self) -> Rect {
        self.as_slice().iter().fold(Rect::EMPTY, |acc, r| acc.union(r))
    }

    /// Intersects every rectangle with `bounds` and drops the ones that become empty.
    pub fn clip(&mut self, bounds: Rect) {
        let mut out = 0;
        for i in 0..self.len {
            let r = self.rects[i].intersect(&bounds);
            if !r.is_empty() {
                self.rects[out] = r;
                out += 1;
            }
        }
        self.len = out;
    }
}
