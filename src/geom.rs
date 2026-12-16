//! Exact integer geometry against the tile grid. A wall tile (tx, ty) is the closed square [tx, tx+1] × [ty, ty+1] in
//! tiles; everything outside the grid counts as wall. Every test here is unchanged by the 180° turn.

use crate::map::Map;
use crate::rules::TILE;
use crate::trig::div_floor;

/// True when a circle at (cx, cy) with radius r overlaps a wall tile: the nearest point of the tile is closer than r.
/// Exactly touching is not overlapping.
pub fn circle_hits_wall(map: &Map, cx: i64, cy: i64, r: i64) -> bool {
    let (tx0, tx1) = (div_floor(cx - r, TILE), div_floor(cx + r, TILE));
    let (ty0, ty1) = (div_floor(cy - r, TILE), div_floor(cy + r, TILE));
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            if !map.is_wall(tx, ty) {
                continue;
            }
            let nx = cx.clamp(tx * TILE, tx * TILE + TILE);
            let ny = cy.clamp(ty * TILE, ty * TILE + TILE);
            let (dx, dy) = (cx - nx, cy - ny);
            if dx * dx + dy * dy < r * r {
                return true;
            }
        }
    }
    false
}

/// True when the closed segment a–b touches the closed box [x0, x1] × [y0, y1].
pub fn segment_touches_box(a: (i64, i64), b: (i64, i64), x0: i64, y0: i64, x1: i64, y1: i64) -> bool {
    if a.0.max(b.0) < x0 || a.0.min(b.0) > x1 || a.1.max(b.1) < y0 || a.1.min(b.1) > y1 {
        return false;
    }
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let side = |x: i64, y: i64| (dx * (y - a.1) - dy * (x - a.0)).signum();
    let s = [side(x0, y0), side(x1, y0), side(x0, y1), side(x1, y1)];
    !(s.iter().all(|&v| v > 0) || s.iter().all(|&v| v < 0))
}

/// Sight: the straight line between two points (milli) touches no wall tile.
pub fn sight(map: &Map, a: (i64, i64), b: (i64, i64)) -> bool {
    let tx0 = (div_floor(a.0.min(b.0), TILE) - 1).max(0);
    let tx1 = div_floor(a.0.max(b.0), TILE).min(map.width - 1);
    let ty0 = (div_floor(a.1.min(b.1), TILE) - 1).max(0);
    let ty1 = div_floor(a.1.max(b.1), TILE).min(map.height - 1);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            if map.is_wall(tx, ty) && segment_touches_box(a, b, tx * TILE, ty * TILE, tx * TILE + TILE, ty * TILE + TILE) {
                return false;
            }
        }
    }
    true
}

pub fn dist2(a: (i64, i64), b: (i64, i64)) -> i64 {
    let (dx, dy) = (a.0 - b.0, a.1 - b.1);
    dx * dx + dy * dy
}

/// The integer square root, rounded down.
pub fn isqrt(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let v = v as u64;
    let mut x = v;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + v / x) / 2;
    }
    x as i64
}
