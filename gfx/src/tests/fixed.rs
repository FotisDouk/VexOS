use super::Lcg;
use crate::fixed::{cos, div, from_int, isqrt, mul, sat, sin, Vec3, ONE};

#[test]
fn sine_exact_points() {
    assert_eq!(sin(0), 0);
    assert_eq!(sin(ONE / 4), ONE);
    assert_eq!(sin(ONE / 2), 0);
    assert_eq!(sin(3 * ONE / 4), -ONE);
    assert_eq!(sin(ONE / 8), 46341); // round(65536 / sqrt 2)
    assert_eq!(cos(0), ONE);
    assert_eq!(cos(ONE / 2), -ONE);
    // only the low 16 bits count
    assert_eq!(sin(ONE + ONE / 4), ONE);
    assert_eq!(sin(-ONE / 4), -ONE);
    assert_eq!(sin(i32::MIN), 0);
    assert_eq!(sin(i32::MAX), sin(0xFFFF));
}

#[test]
fn sine_matches_the_real_one() {
    // The host may use floating point to check the integer table.
    for a in 0..=0xFFFF {
        let want = ((a as f64) / 65536.0 * core::f64::consts::TAU).sin() * 65536.0;
        let got = sin(a);
        assert!((got as f64 - want).abs() <= 1.01, "sin({a}) = {got}, want {want}");
        assert!((cos(a) as f64 - ((a as f64) / 65536.0 * core::f64::consts::TAU).cos() * 65536.0).abs() <= 1.01);
        assert!((sin(-a) + got).abs() <= 1, "sin is odd at {a}");
        assert!((-ONE..=ONE).contains(&got));
    }
}

#[test]
fn arithmetic_saturates() {
    assert_eq!(mul(3 * ONE, ONE / 2), 3 * ONE / 2);
    assert_eq!(mul(-3 * ONE, ONE / 2), -3 * ONE / 2);
    assert_eq!(mul(i32::MAX, i32::MAX), i32::MAX);
    assert_eq!(mul(i32::MIN, i32::MAX), i32::MIN);
    assert_eq!(div(ONE, 2 * ONE), ONE / 2);
    assert_eq!(div(ONE, 0), i32::MAX);
    assert_eq!(div(-1, 0), i32::MIN);
    assert_eq!(div(0, 0), 0);
    assert_eq!(div(i32::MIN, -1), i32::MAX);
    assert_eq!(from_int(3), 3 * ONE);
    assert_eq!(from_int(1 << 20), i32::MAX);
    assert_eq!(sat(i64::MIN), i32::MIN);
}

#[test]
fn integer_square_root() {
    for n in 0..2000u64 {
        let r = isqrt(n);
        assert!(r * r <= n && (r + 1) * (r + 1) > n, "isqrt({n}) = {r}");
    }
    assert_eq!(isqrt(u64::MAX), u32::MAX as u64);
    assert_eq!(isqrt(1 << 62), 1 << 31);
}

#[test]
fn normalize() {
    assert_eq!(Vec3::new(3 * ONE, 0, 0).normalize(), Vec3::new(ONE, 0, 0));
    assert_eq!(Vec3::new(0, -5, 0).normalize(), Vec3::new(0, -ONE, 0));
    assert_eq!(Vec3::ZERO.normalize(), Vec3::ZERO);
    let n = Vec3::new(ONE, ONE, ONE).normalize();
    assert!((n.x - 37837).abs() <= 1 && n.x == n.y && n.y == n.z); // 65536 / sqrt 3
    let mut rng = Lcg(7);
    for _ in 0..5000 {
        let v = Vec3::new(rng.wild(1 << 20), rng.wild(1 << 20), rng.wild(1 << 20));
        let n = v.normalize();
        if v == Vec3::ZERO {
            continue;
        }
        let len2 = n.x as i64 * n.x as i64 + n.y as i64 * n.y as i64 + n.z as i64 * n.z as i64;
        let len = (len2 as f64).sqrt();
        assert!((len - 65536.0).abs() < 4.0, "{v:?} -> {n:?}");
        assert!(n.dot(v.normalize()) > 0);
    }
    assert_eq!(Vec3::new(ONE, 2 * ONE, 0).dot(Vec3::new(3 * ONE, ONE, 7)), 5 * ONE);
    assert_eq!(Vec3::new(i32::MAX, i32::MAX, i32::MAX).dot(Vec3::new(i32::MAX, i32::MAX, i32::MAX)), i32::MAX);
}
