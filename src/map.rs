//! Arenas: the tile grid, the starts, the seeded generator of design 3.1 and the checks of 3.2.

use crate::geom::sight;
use crate::rng::{derive, Rng};
use crate::rules::{Rules, TILE};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Map {
    pub width: i64,
    pub height: i64,
    /// Row-major, `true` = wall.
    pub walls: Vec<bool>,
    /// The two starts (milli): [west, east]. Slot 0 starts facing 0°, slot 1 facing 180°.
    pub starts: [(i64, i64); 2],
    /// The seed the generator made it from, if any.
    pub seed: Option<u64>,
    /// The draw of the seed's stream that passed the checks (0-based).
    pub draw: u32,
}

/// What the checks measured on a map.
#[derive(Clone, Debug, PartialEq)]
pub struct MapStats {
    pub cover_pct10: i64, // walls as tenths of a percent of all tiles
    pub open_pct10: i64,  // share of the sampled open-tile pairs that see each other, tenths of a percent
    pub path: i64,        // shortest tile path between the starts (8 neighbours, no corner cutting)
    pub centre_block: bool,
}

/// The numbers of the map recipe (design 3.1) and its checks (3.2). Step 3 tunes them; `Recipe::BB1` is what `generate`
/// and `check` use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub pieces: (i64, i64),      // wall pieces in the west half, each with its twin (inclusive range)
    pub centre_block: (u64, u64), // chance of the 2 x 2 centre block, num / den
    pub cover: (i64, i64),       // walls, tenths of a percent of all tiles (inclusive)
    pub open: (i64, i64),        // sampled open-tile pairs that see each other, tenths of a percent (inclusive)
    pub path_min: i64,           // tiles between the starts
}

impl Recipe {
    // step 3: the cover band was 11-19%; the recipe never makes more than about 15% (tuning.md)
    pub const BB1: Recipe = Recipe { pieces: (7, 10), centre_block: (1, 2), cover: (110, 160), open: (300, 600), path_min: 30 };

    /// This recipe with some numbers changed, for tuning: `"pieces=9-12,centre=1/2,cover=110-190,open=300-600,path=30"`.
    pub fn with(&self, spec: &str) -> Result<Recipe, String> {
        let mut r = self.clone();
        for kv in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (k, v) = kv.split_once('=').ok_or_else(|| format!("{kv:?}: expected key=value"))?;
            let pair = |sep: char| -> Result<(i64, i64), String> {
                let (a, b) = v.split_once(sep).ok_or_else(|| format!("{k}: expected a{sep}b"))?;
                Ok((a.parse().map_err(|_| format!("{k}: {a:?}"))?, b.parse().map_err(|_| format!("{k}: {b:?}"))?))
            };
            match k {
                "pieces" => r.pieces = pair('-')?,
                "centre" => {
                    let (a, b) = pair('/')?;
                    r.centre_block = (a as u64, b as u64);
                }
                "cover" => r.cover = pair('-')?,
                "open" => r.open = pair('-')?,
                "path" => r.path_min = v.parse().map_err(|_| format!("path: {v:?}"))?,
                _ => return Err(format!("unknown recipe key {k:?}")),
            }
        }
        Ok(r)
    }
}

const FINAL: (i64, i64, i64, i64) = (17, 9, 23, 15); // the zone's last square, tiles x1, y1, x2, y2 (exclusive ends)
const CENTRE_BLOCK: [(i64, i64); 4] = [(19, 11), (20, 11), (19, 12), (20, 12)];
const PAIRS: usize = 400;
const PAIR_SEED: u64 = 0x6262_3120_7061_6972; // "bb1 pair": the fixed sample the openness check uses on every map

impl Map {
    pub fn empty(rules: &Rules) -> Map {
        Map {
            width: rules.width,
            height: rules.height,
            walls: vec![false; (rules.width * rules.height) as usize],
            starts: [(3500, 4500), (rules.w_milli() - 3500, rules.h_milli() - 4500)],
            seed: None,
            draw: 0,
        }
    }

    pub fn is_wall(&self, tx: i64, ty: i64) -> bool {
        if tx < 0 || ty < 0 || tx >= self.width || ty >= self.height {
            return true;
        }
        self.walls[(ty * self.width + tx) as usize]
    }

    pub fn set_wall(&mut self, tx: i64, ty: i64, wall: bool) {
        self.walls[(ty * self.width + tx) as usize] = wall;
    }

    /// The tile that the 180° turn maps (tx, ty) to.
    pub fn rot_tile(&self, tx: i64, ty: i64) -> (i64, i64) {
        (self.width - 1 - tx, self.height - 1 - ty)
    }

    /// This map turned 180°, with the starts swapped so that slot 0 is again the one at the west.
    pub fn rotated(&self) -> Map {
        let mut m = self.clone();
        for ty in 0..self.height {
            for tx in 0..self.width {
                let (rx, ry) = self.rot_tile(tx, ty);
                m.set_wall(rx, ry, self.is_wall(tx, ty));
            }
        }
        let rot = |p: (i64, i64)| (self.width * TILE - p.0, self.height * TILE - p.1);
        m.starts = [rot(self.starts[1]), rot(self.starts[0])];
        m
    }

    pub fn wall_count(&self) -> i64 {
        self.walls.iter().filter(|&&w| w).count() as i64
    }

    /// The rows as text: `#` wall, `.` open.
    pub fn rows(&self) -> Vec<String> {
        (0..self.height)
            .map(|ty| (0..self.width).map(|tx| if self.is_wall(tx, ty) { '#' } else { '.' }).collect())
            .collect()
    }

    /// Builds a map from rows of `#` and `.`, and two starts (milli).
    pub fn from_rows(rows: &[String], starts: [(i64, i64); 2]) -> Result<Map, String> {
        let height = rows.len() as i64;
        let width = rows.first().map(|r| r.chars().count()).unwrap_or(0) as i64;
        let mut walls = Vec::with_capacity((width * height) as usize);
        for (y, r) in rows.iter().enumerate() {
            if r.chars().count() as i64 != width {
                return Err(format!("row {y} is not {width} tiles wide"));
            }
            for c in r.chars() {
                walls.push(match c {
                    '#' => true,
                    '.' => false,
                    _ => return Err(format!("row {y}: unknown tile {c:?}")),
                });
            }
        }
        Ok(Map { width, height, walls, starts, seed: None, draw: 0 })
    }

    /// The walls as rectangles: maximal horizontal runs, merged downward when a run repeats exactly. [x, y, w, h].
    pub fn rects(&self) -> Vec<[i64; 4]> {
        let mut out: Vec<[i64; 4]> = Vec::new();
        let mut open: Vec<usize> = Vec::new(); // indices into `out` that ended on the previous row
        for ty in 0..self.height {
            let mut runs = Vec::new();
            let mut tx = 0;
            while tx < self.width {
                if self.is_wall(tx, ty) {
                    let s = tx;
                    while tx < self.width && self.is_wall(tx, ty) {
                        tx += 1;
                    }
                    runs.push((s, tx - s));
                } else {
                    tx += 1;
                }
            }
            let mut next_open = Vec::new();
            for (s, w) in runs {
                if let Some(&i) = open.iter().find(|&&i| out[i][0] == s && out[i][2] == w && out[i][1] + out[i][3] == ty) {
                    out[i][3] += 1;
                    next_open.push(i);
                } else {
                    out.push([s, ty, w, 1]);
                    next_open.push(out.len() - 1);
                }
            }
            open = next_open;
        }
        out
    }

    pub fn start_tile(&self, slot: usize) -> (i64, i64) {
        (self.starts[slot].0.div_euclid(TILE), self.starts[slot].1.div_euclid(TILE))
    }
}

fn cheb(a: (i64, i64), b: (i64, i64)) -> i64 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// One wall piece: its kind and its tiles relative to its top-left corner.
fn piece(rng: &mut Rng) -> (&'static str, Vec<(i64, i64)>) {
    let kind = *rng.pick(&["bar-h", "bar-h", "bar-v", "bar-v", "block", "ell", "stub"]);
    let rect = |w: i64, h: i64| (0..w).flat_map(|i| (0..h).map(move |j| (i, j))).collect::<Vec<_>>();
    match kind {
        "bar-h" => {
            let (w, h) = (rng.range(3, 7), rng.range(1, 2));
            (kind, rect(w, h))
        }
        "bar-v" => {
            let (w, h) = (rng.range(1, 2), rng.range(3, 6));
            (kind, rect(w, h))
        }
        "block" => {
            let (w, h) = (rng.range(2, 3), rng.range(2, 3));
            (kind, rect(w, h))
        }
        "stub" => {
            let h = rng.range(2, 4);
            (kind, rect(1, h))
        }
        _ => {
            let (a, b) = (rng.range(3, 5), rng.range(3, 5));
            let mut cells: Vec<(i64, i64)> = (0..a).map(|i| (i, 0)).chain((1..b).map(|j| (0, j))).collect();
            let (fx, fy) = (if rng.chance(1, 2) { 1 } else { -1 }, if rng.chance(1, 2) { 1 } else { -1 });
            for c in cells.iter_mut() {
                *c = (c.0 * fx, c.1 * fy);
            }
            let mx = cells.iter().map(|c| c.0).min().unwrap();
            let my = cells.iter().map(|c| c.1).min().unwrap();
            for c in cells.iter_mut() {
                *c = (c.0 - mx, c.1 - my);
            }
            (kind, cells)
        }
    }
}

/// One candidate map from the stream (no checks).
fn draw(rules: &Rules, recipe: &Recipe, rng: &mut Rng) -> Map {
    let mut m = Map::empty(rules);
    let (w, h) = (m.width, m.height);
    let sy = rng.range(4, h - 5);
    let west = (3, sy);
    let east = m.rot_tile(west.0, west.1);
    m.starts = [(west.0 * TILE + 500, west.1 * TILE + 500), (east.0 * TILE + 500, east.1 * TILE + 500)];
    let mut keep = Vec::new();
    for (cx, cy) in [west, east] {
        for x in cx - 2..=cx + 2 {
            for y in cy - 2..=cy + 2 {
                keep.push((x, y));
            }
        }
    }
    for x in FINAL.0..FINAL.2 {
        for y in FINAL.1..FINAL.3 {
            keep.push((x, y));
        }
    }
    let mut walls: Vec<(i64, i64)> = Vec::new();
    if rng.chance(recipe.centre_block.0, recipe.centre_block.1) {
        walls.extend(CENTRE_BLOCK);
    }
    let target = rng.range(recipe.pieces.0, recipe.pieces.1);
    let (mut placed, mut tries) = (0, 0);
    while placed < target && tries < 600 {
        tries += 1;
        let (kind, rel) = piece(rng);
        let pw = rel.iter().map(|c| c.0).max().unwrap() + 1;
        let ph = rel.iter().map(|c| c.1).max().unwrap() + 1;
        let (x0, y0) = if kind == "stub" {
            let x0 = rng.range(6, w / 2 - 1 - pw);
            (x0, if rng.chance(1, 2) { 0 } else { h - ph })
        } else {
            (rng.range(2, w / 2 - pw), rng.range(2, h - 2 - ph))
        };
        let cells: Vec<(i64, i64)> = rel.iter().map(|c| (x0 + c.0, y0 + c.1)).collect();
        let twins: Vec<(i64, i64)> = cells.iter().map(|c| m.rot_tile(c.0, c.1)).collect();
        let both: Vec<(i64, i64)> = cells.iter().chain(twins.iter()).copied().collect();
        if both.iter().any(|c| keep.contains(c)) {
            continue;
        }
        // gaps of at least 2 open tiles to every other wall, its own twin included
        if both.iter().any(|c| walls.iter().any(|e| cheb(*c, *e) < 3)) {
            continue;
        }
        if cells.iter().any(|c| twins.iter().any(|t| cheb(*c, *t) < 3)) {
            continue;
        }
        walls.extend(both);
        placed += 1;
    }
    for (x, y) in walls {
        m.set_wall(x, y, true);
    }
    m
}

/// The map of a seed: the first draw of the seed's stream that passes every check (design 3.1, step 6).
pub fn generate(rules: &Rules, seed: u64) -> Map {
    generate_with(rules, &Recipe::BB1, seed)
}

/// The same with another recipe (tuning).
pub fn generate_with(rules: &Rules, recipe: &Recipe, seed: u64) -> Map {
    let mut rng = Rng::new(derive(seed, "map"));
    for d in 0..100_000u32 {
        let mut m = draw(rules, recipe, &mut rng);
        // cheap rejects first; check() repeats them
        let cover = m.wall_count() * 1000 / (m.width * m.height);
        if !(recipe.cover.0..=recipe.cover.1).contains(&cover) {
            continue;
        }
        if check_with(rules, recipe, &m).is_ok() {
            m.seed = Some(seed);
            m.draw = d;
            return m;
        }
    }
    panic!("seed {seed}: no map passed the checks in 100,000 draws");
}

/// 4-neighbour flood fill of open tiles from one tile.
fn flood(m: &Map, from: (i64, i64)) -> Vec<bool> {
    let mut seen = vec![false; m.walls.len()];
    if m.is_wall(from.0, from.1) {
        return seen;
    }
    let mut todo = vec![from];
    seen[(from.1 * m.width + from.0) as usize] = true;
    while let Some((x, y)) = todo.pop() {
        for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
            if !m.is_wall(nx, ny) && !seen[(ny * m.width + nx) as usize] {
                seen[(ny * m.width + nx) as usize] = true;
                todo.push((nx, ny));
            }
        }
    }
    seen
}

/// Shortest tile path, 8 neighbours, a diagonal step only when both tiles beside it are open. -1 if none.
pub fn path_len(m: &Map, a: (i64, i64), b: (i64, i64)) -> i64 {
    let mut dist = vec![-1i64; m.walls.len()];
    let idx = |x: i64, y: i64| (y * m.width + x) as usize;
    let mut q = std::collections::VecDeque::new();
    dist[idx(a.0, a.1)] = 0;
    q.push_back(a);
    while let Some((x, y)) = q.pop_front() {
        if (x, y) == b {
            return dist[idx(x, y)];
        }
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let (nx, ny) = (x + dx, y + dy);
            if m.is_wall(nx, ny) || dist[idx(nx, ny)] >= 0 {
                continue;
            }
            if dx != 0 && dy != 0 && (m.is_wall(x + dx, y) || m.is_wall(x, y + dy)) {
                continue;
            }
            dist[idx(nx, ny)] = dist[idx(x, y)] + 1;
            q.push_back((nx, ny));
        }
    }
    -1
}

/// The checks of design 3.2. Ok with what they measured, or the first rule the map breaks.
pub fn check(rules: &Rules, m: &Map) -> Result<MapStats, String> {
    check_with(rules, &Recipe::BB1, m)
}

/// The same with another recipe's bands (tuning).
pub fn check_with(rules: &Rules, recipe: &Recipe, m: &Map) -> Result<MapStats, String> {
    if m.width != rules.width || m.height != rules.height {
        return Err("size".into());
    }
    // Symmetric: every wall's 180° twin is a wall, and the starts are twins.
    for ty in 0..m.height {
        for tx in 0..m.width {
            let (rx, ry) = m.rot_tile(tx, ty);
            if m.is_wall(tx, ty) != m.is_wall(rx, ry) {
                return Err(format!("not symmetric at tile ({tx}, {ty})"));
            }
        }
    }
    if rules.rot(m.starts[0].0, m.starts[0].1) != m.starts[1] {
        return Err("starts are not 180° twins".into());
    }
    let (sx, sy) = m.start_tile(0);
    if m.starts[0] != (sx * TILE + 500, sy * TILE + 500) || sx != 3 || !(4..=19).contains(&sy) {
        return Err("west start is not at x 3.5 on a row 4-19".into());
    }
    // Safe starts: a clear 5 × 5 square around each start.
    for slot in 0..2 {
        let (cx, cy) = m.start_tile(slot);
        for x in cx - 2..=cx + 2 {
            for y in cy - 2..=cy + 2 {
                if m.is_wall(x, y) {
                    return Err(format!("start {slot} is not clear at tile ({x}, {y})"));
                }
            }
        }
    }
    // Open middle: the zone's last square is open, except for the whole 2 × 2 centre block or none of it.
    let block = CENTRE_BLOCK.iter().filter(|c| m.is_wall(c.0, c.1)).count();
    if block != 0 && block != 4 {
        return Err("centre block is partial".into());
    }
    for x in FINAL.0..FINAL.2 {
        for y in FINAL.1..FINAL.3 {
            if m.is_wall(x, y) && !CENTRE_BLOCK.contains(&(x, y)) {
                return Err(format!("wall in the final square at ({x}, {y})"));
            }
        }
    }
    // Cover: walls on 11-16% of the tiles (the recipe's band).
    let tiles = m.width * m.height;
    let cover = m.wall_count() * 1000 / tiles;
    if !(recipe.cover.0..=recipe.cover.1).contains(&cover) {
        return Err(format!("cover {}.{}%", cover / 10, cover % 10));
    }
    // Passable: every open tile can be reached from both starts. A tank (radius 0.45) at an open tile's centre touches
    // no other tile, and moving between the centres of two side-by-side open tiles it touches only those two, so tile
    // reachability is exactly tank reachability.
    let open_tiles = tiles - m.wall_count();
    for slot in 0..2 {
        let reach = flood(m, m.start_tile(slot)).iter().filter(|&&r| r).count() as i64;
        if reach != open_tiles {
            return Err(format!("{} open tiles can't be reached from start {slot}", open_tiles - reach));
        }
    }
    // The starts can't see each other, and the path between them is at least 30 tiles (always true: they are 33 columns
    // apart; kept as a floor, see tuning.md).
    if sight(m, m.starts[0], m.starts[1]) {
        return Err("the starts see each other".into());
    }
    let path = path_len(m, m.start_tile(0), m.start_tile(1));
    if path < recipe.path_min {
        return Err(format!("path between starts is {path} tiles"));
    }
    // Not a maze: 30-60% of a fixed sample of open-tile pairs see each other.
    let opens: Vec<(i64, i64)> = (0..tiles)
        .filter(|i| !m.walls[*i as usize])
        .map(|i| ((i % m.width) * TILE + 500, (i / m.width) * TILE + 500))
        .collect();
    let mut prng = Rng::new(PAIR_SEED);
    let mut seen = 0;
    for _ in 0..PAIRS {
        let a = *prng.pick(&opens);
        let b = *prng.pick(&opens);
        if sight(m, a, b) {
            seen += 1;
        }
    }
    let open = seen * 1000 / PAIRS as i64;
    if !(recipe.open.0..=recipe.open.1).contains(&open) {
        return Err(format!("openness {}.{}%", open / 10, open % 10));
    }
    Ok(MapStats { cover_pct10: cover, open_pct10: open, path, centre_block: block == 4 })
}

/// A random map with no symmetry, for engine tests only: random blocks, starts in the west and east thirds.
pub fn scramble(rules: &Rules, seed: u64) -> Map {
    let mut rng = Rng::new(derive(seed, "scramble"));
    let mut m = Map::empty(rules);
    let s0 = (rng.range(1, 8), rng.range(1, m.height - 2));
    let s1 = (rng.range(m.width - 9, m.width - 2), rng.range(1, m.height - 2));
    for _ in 0..rng.range(6, 18) {
        let (x, y) = (rng.range(0, m.width - 1), rng.range(0, m.height - 1));
        let (w, h) = (rng.range(1, 4), rng.range(1, 4));
        for tx in x..(x + w).min(m.width) {
            for ty in y..(y + h).min(m.height) {
                if cheb((tx, ty), s0) > 1 && cheb((tx, ty), s1) > 1 {
                    m.set_wall(tx, ty, true);
                }
            }
        }
    }
    m.starts = [
        (s0.0 * TILE + rng.range(450, 550), s0.1 * TILE + rng.range(450, 550)),
        (s1.0 * TILE + rng.range(450, 550), s1.1 * TILE + rng.range(450, 550)),
    ];
    m
}
