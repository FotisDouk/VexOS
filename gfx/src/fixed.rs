//! 16.16 fixed point: the number format of the 3D renderer and of the `.vex` 3D calls.
//!
//! A value `v` stands for `v / 65536`. Angles are fractions of a turn in the same format, so
//! [`ONE`] (65,536) is a full turn and only the low 16 bits of an angle matter. Every function
//! saturates instead of overflowing and never panics.

/// 1.0.
pub const ONE: i32 = 1 << 16;

/// The number of fraction bits.
pub const FRAC_BITS: u32 = 16;

/// `v` clamped into an `i32`.
pub const fn sat(v: i64) -> i32 {
    if v > i32::MAX as i64 {
        i32::MAX
    } else if v < i32::MIN as i64 {
        i32::MIN
    } else {
        v as i32
    }
}

/// The whole number `n` as 16.16 (saturated).
pub const fn from_int(n: i32) -> i32 {
    sat((n as i64) << 16)
}

/// `a * b` (rounded toward minus infinity, saturated).
pub const fn mul(a: i32, b: i32) -> i32 {
    sat((a as i64 * b as i64) >> 16)
}

/// `a / b` (rounded toward zero, saturated). Dividing by zero gives the largest value with the
/// sign of `a`, or 0 for `0 / 0`.
pub const fn div(a: i32, b: i32) -> i32 {
    if b == 0 {
        return if a > 0 {
            i32::MAX
        } else if a < 0 {
            i32::MIN
        } else {
            0
        };
    }
    sat(((a as i64) << 16) / b as i64)
}

/// The integer square root of `n` (the largest `r` with `r * r <= n`).
pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = 1u64 << (64 - n.leading_zeros()).div_ceil(2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// The entries of the sine table per quarter turn (the full table has 4 x 1024 = 4,096).
const QUARTER: usize = 1024;

/// `sin(k / 4096 turns)` for `k` in `0..=1024`, as 16.16, rounded to nearest. Computed at compile
/// time by a Taylor series in 2.60 fixed point (`i128`), so the crate holds no floating point.
static SIN_TABLE: [i32; QUARTER + 1] = sin_table();

const fn sin_table() -> [i32; QUARTER + 1] {
    // pi / 2048 (the step of the table in radians) as 2.60 fixed point is pi * 2^49.
    const STEP: i128 = 1_768_559_438_007_110;
    const S: u32 = 60;
    let mut t = [0i32; QUARTER + 1];
    let mut k = 0;
    while k <= QUARTER {
        let x = STEP * k as i128;
        let x2 = (x * x) >> S;
        // sin x = x - x^3/3! + x^5/5! - ...
        let mut term = x;
        let mut sum = x;
        let mut n = 1i128;
        while n < 30 {
            term = -((term * x2) >> S) / ((n + 1) * (n + 2));
            sum += term;
            n += 2;
        }
        // to 16.16, rounded to nearest
        t[k] = ((sum + (1i128 << (S - 17))) >> (S - 16)) as i32;
        k += 1;
    }
    t
}

/// The table entry for `i` in `0..4096`, the whole turn.
fn sin_entry(i: usize) -> i32 {
    let j = i % QUARTER;
    match (i / QUARTER) % 4 {
        0 => SIN_TABLE[j],
        1 => SIN_TABLE[QUARTER - j],
        2 => -SIN_TABLE[j],
        _ => -SIN_TABLE[QUARTER - j],
    }
}

/// The sine of `angle` (16.16 turns: `ONE / 4` is 90 degrees), as 16.16 in `-ONE..=ONE`. Linear
/// between the 4,096 table entries, so within 1.01 of the true value times 65,536; exact at
/// multiples of a quarter turn.
pub fn sin(angle: i32) -> i32 {
    let a = (angle as u32 & 0xFFFF) as usize;
    let (i, frac) = (a >> 4, (a & 15) as i32);
    let s0 = sin_entry(i);
    if frac == 0 {
        return s0;
    }
    let s1 = sin_entry((i + 1) % (4 * QUARTER));
    s0 + (((s1 - s0) * frac + 8) >> 4)
}

/// The cosine of `angle` (16.16 turns).
pub fn cos(angle: i32) -> i32 {
    sin(angle.wrapping_add(ONE / 4))
}

/// A point or a direction, 16.16 per axis.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct Vec3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0, y: 0, z: 0 };

    pub const fn new(x: i32, y: i32, z: i32) -> Vec3 {
        Vec3 { x, y, z }
    }

    /// From whole numbers (saturated).
    pub const fn from_ints(x: i32, y: i32, z: i32) -> Vec3 {
        Vec3 { x: from_int(x), y: from_int(y), z: from_int(z) }
    }

    /// The dot product as 16.16 (saturated).
    pub fn dot(self, o: Vec3) -> i32 {
        let d = self.x as i128 * o.x as i128 + self.y as i128 * o.y as i128 + self.z as i128 * o.z as i128;
        sat((d >> 16).clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }

    /// The same direction with length [`ONE`] (to within rounding), or [`Vec3::ZERO`] for the zero
    /// vector.
    pub fn normalize(self) -> Vec3 {
        let (x, y, z) = unit(self.x as i128, self.y as i128, self.z as i128);
        Vec3 { x, y, z }
    }
}

/// The direction of `(x, y, z)` with length [`ONE`], or zero. Any `i128` input works: it is first
/// shifted down to at most 30 bits per axis.
pub(crate) fn unit(x: i128, y: i128, z: i128) -> (i32, i32, i32) {
    let m = x.unsigned_abs().max(y.unsigned_abs()).max(z.unsigned_abs());
    if m == 0 {
        return (0, 0, 0);
    }
    let bits = 128 - m.leading_zeros();
    let (x, y, z) = if bits > 30 {
        let s = bits - 30;
        ((x >> s) as i64, (y >> s) as i64, (z >> s) as i64)
    } else {
        // scale small vectors up, so the result keeps its precision
        let s = 30 - bits;
        ((x << s) as i64, (y << s) as i64, (z << s) as i64)
    };
    let len = isqrt((x * x + y * y + z * z) as u64) as i64;
    if len == 0 {
        return (0, 0, 0);
    }
    let f = |v: i64| sat((v << 16) / len);
    (f(x), f(y), f(z))
}
