//! Integer trigonometry. Headings are tenths of a degree, 0..3600: 0 points right (+x), 900 down (+y), clockwise on
//! the screen. Sines and cosines are scaled by `SCALE` (1,000,000) and come from the frozen table in `sin_table.rs`.

use crate::sin_table::SIN_Q;

pub const SCALE: i64 = 1_000_000;
pub const FULL: i32 = 3600;
pub const HALF: i32 = 1800;

/// A heading brought into 0..3600.
pub fn norm(h: i32) -> i32 {
    h.rem_euclid(FULL)
}

/// sin(h) × SCALE. Built from the quarter wave so that sin(h + 1800) == -sin(h) exactly.
pub fn sin(h: i32) -> i64 {
    let h = norm(h) as usize;
    match h {
        0..=900 => SIN_Q[h],
        901..=1800 => SIN_Q[1800 - h],
        1801..=2700 => -SIN_Q[h - 1800],
        _ => -SIN_Q[3600 - h],
    }
}

/// cos(h) × SCALE.
pub fn cos(h: i32) -> i64 {
    sin(h + 900)
}

/// a / b rounded to the nearest integer, halves away from zero (b > 0). Symmetric: div_round(-a, b) == -div_round(a, b),
/// which the 180° mirror test depends on.
pub fn div_round(a: i64, b: i64) -> i64 {
    debug_assert!(b > 0);
    if a >= 0 {
        (a + b / 2) / b
    } else {
        -((-a + b / 2) / b)
    }
}

/// a / b rounded down (b > 0).
pub fn div_floor(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// The offset `dist` along heading `h`, in the same unit as `dist`.
pub fn along(dist: i64, h: i32) -> (i64, i64) {
    (div_round(dist * cos(h), SCALE), div_round(dist * sin(h), SCALE))
}

/// The heading of the vector (dx, dy), rounded to the nearest tenth of a degree. (0, 0) gives 0.
/// atan2(-dx, -dy) == atan2(dx, dy) + 1800 (mod 3600) exactly.
pub fn atan2(dx: i64, dy: i64) -> i32 {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let (ax, ay) = (dx.unsigned_abs() as i128, dy.unsigned_abs() as i128);
    // The angle a in 0..=900 with tan(a) closest to ay / ax: the largest i with sin(i)/cos(i) <= ay/ax, then the nearer
    // of i and i + 1 by the perpendicular distance |sin·ax − cos·ay|.
    let below = |i: usize| (SIN_Q[i] as i128) * ax <= (SIN_Q[900 - i] as i128) * ay;
    let (mut lo, mut hi) = (0usize, 900usize); // below(lo) holds (sin 0 = 0)
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if below(mid) {
            lo = mid
        } else {
            hi = mid - 1
        }
    }
    let err = |i: usize| ((SIN_Q[i] as i128) * ax - (SIN_Q[900 - i] as i128) * ay).abs();
    let a = if lo < 900 && err(lo + 1) < err(lo) { lo + 1 } else { lo } as i32;
    let h = match (dx >= 0, dy >= 0) {
        (true, true) => a,
        (false, true) => HALF - a,
        (false, false) => HALF + a,
        (true, false) => FULL - a,
    };
    norm(h)
}

/// The signed difference to turn from `from` to `to` the shorter way, in -1799..=1800. Exactly opposite gives +1800
/// (clockwise, rule 1.4).
pub fn turn_diff(from: i32, to: i32) -> i32 {
    let d = norm(to - from);
    if d <= HALF {
        d
    } else {
        d - FULL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_float_and_is_symmetric() {
        for h in 0..3600 {
            let f = (h as f64 / 10.0).to_radians();
            assert!((sin(h) as f64 - f.sin() * 1e6).abs() <= 1.0, "sin {h}");
            assert!((cos(h) as f64 - f.cos() * 1e6).abs() <= 1.0, "cos {h}");
            assert_eq!(sin(h + 1800), -sin(h));
            assert_eq!(cos(h + 1800), -cos(h));
        }
    }

    #[test]
    fn atan2_round_trips_and_is_equivariant() {
        for h in 0..3600 {
            let (dx, dy) = along(100_000, h);
            assert_eq!(atan2(dx, dy), h, "heading {h}");
            assert_eq!(atan2(-dx, -dy), norm(h + 1800));
        }
        for (dx, dy) in [(3, 7), (-5, 2), (0, -9), (-1, 0), (12345, -678)] {
            assert_eq!(atan2(-dx, -dy), norm(atan2(dx, dy) + 1800));
        }
    }

    #[test]
    fn rounding_is_symmetric() {
        for a in -2000..2000 {
            assert_eq!(div_round(-a, 7), -div_round(a, 7));
        }
        assert_eq!(turn_diff(0, 1800), 1800);
        assert_eq!(turn_diff(1800, 0), 1800);
        assert_eq!(turn_diff(100, 3500), -200);
    }
}
