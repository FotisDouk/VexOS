use super::Lcg;
use crate::{Damage, Rect, DAMAGE_CAP, MERGE_SLACK};

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

#[test]
fn empty_and_edges() {
    assert!(r(5, 5, 0, 3).is_empty());
    assert!(r(5, 5, 3, 0).is_empty());
    assert!(r(5, 5, -1, 3).is_empty());
    assert!(r(5, 5, 3, -7).is_empty());
    assert!(!r(5, 5, 1, 1).is_empty());
    assert!(Rect::EMPTY.is_empty());
    assert_eq!(r(10, 20, 30, 40).right(), 40);
    assert_eq!(r(10, 20, 30, 40).bottom(), 60);
    assert_eq!(r(i32::MAX, i32::MAX, i32::MAX, i32::MAX).right(), i32::MAX as i64 * 2);
    assert_eq!(r(i32::MIN, 0, 5, 5).right(), i32::MIN as i64 + 5);
}

#[test]
fn area() {
    assert_eq!(r(0, 0, 3, 4).area(), 12);
    assert_eq!(r(0, 0, 0, 4).area(), 0);
    assert_eq!(r(0, 0, -3, -4).area(), 0);
    assert_eq!(r(0, 0, i32::MAX, i32::MAX).area(), (i32::MAX as u64) * (i32::MAX as u64));
}

#[test]
fn intersect_cases() {
    let a = r(0, 0, 10, 10);
    assert_eq!(a.intersect(&r(5, 5, 10, 10)), r(5, 5, 5, 5));
    assert_eq!(a.intersect(&r(-5, -5, 10, 10)), r(0, 0, 5, 5));
    assert_eq!(a.intersect(&r(2, 3, 4, 5)), r(2, 3, 4, 5));
    assert_eq!(a.intersect(&r(-100, -100, 1000, 1000)), a);
    // touching edges share no pixel
    assert_eq!(a.intersect(&r(10, 0, 5, 5)), Rect::EMPTY);
    assert_eq!(a.intersect(&r(0, 10, 5, 5)), Rect::EMPTY);
    assert_eq!(a.intersect(&r(9, 9, 5, 5)), r(9, 9, 1, 1));
    // empty operands
    assert_eq!(a.intersect(&r(3, 3, 0, 5)), Rect::EMPTY);
    assert_eq!(r(3, 3, -2, 5).intersect(&a), Rect::EMPTY);
    // commutative
    let b = r(7, -3, 9, 6);
    assert_eq!(a.intersect(&b), b.intersect(&a));
    assert_eq!(a.intersect(&b), r(7, 0, 3, 3));
}

#[test]
fn union_cases() {
    let a = r(0, 0, 10, 10);
    assert_eq!(a.union(&r(20, 5, 5, 5)), r(0, 0, 25, 10));
    assert_eq!(a.union(&r(-5, -5, 2, 2)), r(-5, -5, 15, 15));
    assert_eq!(a.union(&r(2, 2, 3, 3)), a);
    // an empty rectangle is ignored, wherever it is
    assert_eq!(a.union(&r(500, 500, 0, 9)), a);
    assert_eq!(r(500, 500, -1, 9).union(&a), a);
    assert_eq!(Rect::EMPTY.union(&Rect::EMPTY), Rect::EMPTY);
    assert_eq!(r(7, 7, 0, 0).union(&r(9, 9, -1, 4)), Rect::EMPTY);
}

#[test]
fn contains_cases() {
    let a = r(-3, 4, 5, 2); // x -3..2, y 4..6
    assert!(a.contains(-3, 4));
    assert!(a.contains(1, 5));
    assert!(!a.contains(2, 5));
    assert!(!a.contains(1, 6));
    assert!(!a.contains(-4, 4));
    assert!(!a.contains(0, 3));
    assert!(!r(0, 0, 0, 5).contains(0, 0));
    assert!(a.contains_rect(&r(-3, 4, 5, 2)));
    assert!(a.contains_rect(&r(-2, 5, 1, 1)));
    assert!(!a.contains_rect(&r(-2, 5, 5, 1)));
    assert!(!a.contains_rect(&r(-4, 4, 2, 2)));
    // an empty rectangle is inside everything, but an empty one holds only empty ones
    assert!(a.contains_rect(&r(100, 100, 0, 0)));
    assert!(Rect::EMPTY.contains_rect(&Rect::EMPTY));
    assert!(!Rect::EMPTY.contains_rect(&r(0, 0, 1, 1)));
}

#[test]
fn overlaps_cases() {
    let a = r(0, 0, 4, 4);
    assert!(a.overlaps(&r(3, 3, 4, 4)));
    assert!(!a.overlaps(&r(4, 0, 4, 4)));
    assert!(!a.overlaps(&r(0, 4, 4, 4)));
    assert!(!a.overlaps(&r(1, 1, 0, 0)));
    assert!(a.overlaps(&a));
    assert!(!Rect::EMPTY.overlaps(&Rect::EMPTY));
}

#[test]
fn translate_cases() {
    assert_eq!(r(1, 2, 3, 4).translate(10, -5), r(11, -3, 3, 4));
    assert_eq!(r(i32::MAX - 1, i32::MIN + 1, 3, 4).translate(10, -10), r(i32::MAX, i32::MIN, 3, 4));
}

#[test]
fn extremes_do_not_overflow() {
    let big = r(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
    let far = r(i32::MAX - 5, i32::MAX - 5, i32::MAX, i32::MAX);
    let all = [big, far, r(i32::MIN, 0, i32::MAX, 1), r(0, i32::MIN, 1, i32::MAX), r(i32::MAX, i32::MAX, 1, 1), Rect::EMPTY];
    for a in &all {
        let _ = (a.right(), a.bottom(), a.area(), a.is_empty());
        for b in &all {
            let i = a.intersect(b);
            let u = a.union(b);
            let _ = (a.overlaps(b), a.contains_rect(b), a.contains(b.x, b.y));
            // the intersection lies inside both, the union holds both unless it saturated
            assert!(a.contains_rect(&i) && b.contains_rect(&i));
            let _ = u.area();
        }
    }
    // a union that fits is exact
    assert_eq!(big.union(&r(i32::MIN, i32::MIN, 1, 1)), big);
    // one that does not fit saturates its size instead of wrapping
    let u = r(i32::MIN, 0, 1, 1).union(&r(i32::MAX, 0, 1, 1));
    assert_eq!((u.x, u.w), (i32::MIN, i32::MAX));
    assert_eq!(big.intersect(&far), r(i32::MAX - 5, i32::MAX - 5, 5, 5).intersect(&big));
}

// ---- Damage ----

/// Whether every pixel of `rect` (clipped to `within`) is covered by the list.
fn covered(d: &Damage, rect: Rect, within: Rect) -> bool {
    let rect = rect.intersect(&within);
    for y in rect.y..rect.bottom() as i32 {
        for x in rect.x..rect.right() as i32 {
            if !d.iter().any(|q| q.contains(x, y)) {
                return false;
            }
        }
    }
    true
}

#[test]
fn damage_ignores_empty() {
    let mut d = Damage::new();
    assert!(d.is_empty());
    d.add(r(1, 1, 0, 5));
    d.add(r(1, 1, 5, -1));
    assert!(d.is_empty());
    assert_eq!(d.bounds(), Rect::EMPTY);
    assert_eq!(d.len(), 0);
}

#[test]
fn damage_keeps_far_apart_rects_separate() {
    let mut d = Damage::new();
    d.add(r(0, 0, 100, 100));
    d.add(r(500, 500, 100, 100));
    assert_eq!(d.len(), 2);
    assert_eq!(d.bounds(), r(0, 0, 600, 600));
    d.clear();
    assert!(d.is_empty());
}

#[test]
fn damage_merge_rule() {
    // contained: merges into the container
    let mut d = Damage::new();
    d.add(r(0, 0, 100, 100));
    d.add(r(10, 10, 20, 20));
    assert_eq!(d.as_slice(), &[r(0, 0, 100, 100)]);

    // touching with the same extent: union area == sum
    let mut d = Damage::new();
    d.add(r(0, 0, 100, 10));
    d.add(r(100, 0, 100, 10));
    assert_eq!(d.as_slice(), &[r(0, 0, 200, 10)]);

    // a gap of g pixels over height h merges when g*h <= MERGE_SLACK: 8 * 64 = 512
    let mut d = Damage::new();
    d.add(r(0, 0, 100, 64));
    d.add(r(108, 0, 100, 64));
    assert_eq!(d.len(), 1);
    assert_eq!(d.bounds(), r(0, 0, 208, 64));
    assert_eq!(8 * 64, MERGE_SLACK);
    // one pixel more of gap does not
    let mut d = Damage::new();
    d.add(r(0, 0, 100, 64));
    d.add(r(109, 0, 100, 64));
    assert_eq!(d.len(), 2);

    // a plus sign: they overlap, but the box would repaint far more than they cover
    let mut d = Damage::new();
    d.add(r(0, 40, 100, 20));
    d.add(r(40, 0, 20, 100));
    assert_eq!(d.len(), 2);
}

#[test]
fn damage_merges_in_chains() {
    // C joins A and B, which were apart: all three become one.
    let mut d = Damage::new();
    d.add(r(0, 0, 50, 50));
    d.add(r(100, 0, 50, 50));
    assert_eq!(d.len(), 2);
    d.add(r(50, 0, 50, 50));
    assert_eq!(d.as_slice(), &[r(0, 0, 150, 50)]);
}

#[test]
fn damage_cap_merges_the_nearest() {
    let mut d = Damage::new();
    // 32 rectangles 1000 apart never merge
    for i in 0..DAMAGE_CAP as i32 {
        d.add(r(i * 1000, 0, 10, 10));
    }
    assert_eq!(d.len(), DAMAGE_CAP);
    // the 33rd joins the one it is nearest to; the others stay as they are
    d.add(r(5000, 40, 10, 10));
    assert_eq!(d.len(), DAMAGE_CAP);
    assert!(d.iter().any(|q| *q == r(5000, 0, 10, 50)), "{:?}", d.as_slice());
    assert_eq!(d.iter().map(|q| q.area()).sum::<u64>(), 31 * 100 + 500);
    // a big one that covers several swallows them
    d.add(r(-5, -5, 3020, 20));
    assert!(d.len() <= DAMAGE_CAP - 3, "{:?}", d.as_slice());
    assert_eq!(d.bounds(), r(-5, -5, 31 * 1000 + 15, 55));
}

#[test]
fn damage_clip() {
    let mut d = Damage::new();
    d.add(r(-10, -10, 20, 20));
    d.add(r(200, 200, 10, 10));
    d.add(r(50, 50, 10, 10));
    d.clip(r(0, 0, 100, 100));
    assert_eq!(d.len(), 2);
    assert!(d.iter().any(|q| *q == r(0, 0, 10, 10)));
    assert!(d.iter().any(|q| *q == r(50, 50, 10, 10)));
    d.clip(r(0, 0, 0, 0));
    assert!(d.is_empty());
}

#[test]
fn damage_random_coverage() {
    let mut rng = Lcg(0x1234_5678_9ABC_DEF0);
    let screen = r(0, 0, 160, 120);
    for round in 0..6 {
        let mut d = Damage::new();
        let mut added = alloc::vec::Vec::new();
        let n = 150 + round * 60;
        for _ in 0..n {
            // a mix of small, medium and screen-sized rectangles, some outside the screen
            let (mw, mh) = match rng.next() % 4 {
                0 => (6, 6),
                1 => (40, 30),
                2 => (200, 150),
                _ => (3, 100),
            };
            let rect = r(rng.range(-50, 200), rng.range(-50, 170), rng.range(-2, mw), rng.range(-2, mh));
            d.add(rect);
            added.push(rect);
            assert!(d.len() <= DAMAGE_CAP);
        }
        // every pixel of every added rectangle is covered by the list
        for a in &added {
            assert!(covered(&d, *a, r(-100, -100, 500, 400)), "{a:?} not covered, round {round}");
        }
        // after clipping, everything inside the clip is still covered
        d.clip(screen);
        assert!(d.len() <= DAMAGE_CAP);
        for q in d.iter() {
            assert!(screen.contains_rect(q) && !q.is_empty());
        }
        for a in &added {
            assert!(covered(&d, *a, screen), "{a:?} not covered after clip, round {round}");
        }
    }
}

#[test]
fn damage_random_wild_values_never_panic() {
    let mut rng = Lcg(99);
    let mut d = Damage::new();
    for _ in 0..2000 {
        d.add(r(rng.wild(100), rng.wild(100), rng.wild(100), rng.wild(100)));
        assert!(d.len() <= DAMAGE_CAP);
        let _ = d.bounds();
    }
    d.clip(r(i32::MIN, i32::MIN, i32::MAX, i32::MAX));
    d.clip(r(-10, -10, 20, 20));
}
