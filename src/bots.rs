//! Two test bots written in Rust (design 8.1, step 1), plus `chaos` for fuzzing. They exist to exercise the engine, not
//! to be good; the house bots of step 3 are JS. Every bot here runs inside `Canonical`, so it acts only on positions
//! relative to its own start.
//!
//! - `sentry`: stays at its start, aims straight at the enemy when it sees it and fires; walks to the middle when the
//!   zone is about to reach it.
//! - `seeker`: drives a tile path to where the enemy was last seen (or to its start), keeps 6-10 tiles away when in sight
//!   and strafes, leads its shots for straight-line motion, and heads for the middle once the zone closes.
//! - `chaos`: random orders from its seed (fuzz only).

use crate::api::*;
use crate::geom::{dist2, isqrt};
use crate::map::Map;
use crate::rng::Rng;
use crate::rules::{Rules, TILE};
use crate::trig::{along, atan2, turn_diff};

pub const NAMES: [&str; 3] = ["sentry", "seeker", "chaos"];

pub fn by_name(name: &str) -> Option<Box<dyn Controller>> {
    Some(match name {
        "sentry" => Box::new(Canonical::new(Sentry::default())),
        "seeker" => Box::new(Canonical::new(Seeker::default())),
        "chaos" => Box::new(Canonical::new(Chaos::default())),
        _ => return None,
    })
}

/// A distance field over tiles from one goal tile (8 neighbours, no corner cutting), and the step toward it.
#[derive(Default)]
struct Paths {
    goal: Option<(i64, i64)>,
    dist: Vec<i64>,
}

impl Paths {
    fn toward(&mut self, map: &Map, from: (i64, i64), goal: (i64, i64)) -> (i64, i64) {
        let idx = |x: i64, y: i64| (y * map.width + x) as usize;
        if self.goal != Some(goal) {
            self.goal = Some(goal);
            self.dist = vec![i64::MAX; map.walls.len()];
            let mut q = std::collections::VecDeque::new();
            if !map.is_wall(goal.0, goal.1) {
                self.dist[idx(goal.0, goal.1)] = 0;
                q.push_back(goal);
            }
            while let Some((x, y)) = q.pop_front() {
                for (dx, dy) in NEIGHBOURS {
                    let (nx, ny) = (x + dx, y + dy);
                    if !step_ok(map, x, y, dx, dy) || self.dist[idx(nx, ny)] != i64::MAX {
                        continue;
                    }
                    self.dist[idx(nx, ny)] = self.dist[idx(x, y)] + 1;
                    q.push_back((nx, ny));
                }
            }
        }
        if map.is_wall(from.0, from.1) {
            return goal;
        }
        let mut best = from;
        let mut bd = self.dist[idx(from.0, from.1)];
        for (dx, dy) in NEIGHBOURS {
            let (nx, ny) = (from.0 + dx, from.1 + dy);
            if step_ok(map, from.0, from.1, dx, dy) && self.dist[idx(nx, ny)] < bd {
                bd = self.dist[idx(nx, ny)];
                best = (nx, ny);
            }
        }
        best
    }
}

const NEIGHBOURS: [(i64, i64); 8] = [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (-1, -1), (1, -1)];

fn step_ok(map: &Map, x: i64, y: i64, dx: i64, dy: i64) -> bool {
    !map.is_wall(x + dx, y + dy) && (dx == 0 || dy == 0 || (!map.is_wall(x + dx, y) && !map.is_wall(x, y + dy)))
}

fn tile_of(x: i64, y: i64) -> (i64, i64) {
    (x.div_euclid(TILE), y.div_euclid(TILE))
}

fn centre(t: (i64, i64)) -> (i64, i64) {
    (t.0 * TILE + 500, t.1 * TILE + 500)
}

/// Steering toward a point: the body heading and the drive.
fn steer(me: &MeView, to: (i64, i64)) -> (i32, i64) {
    let want = atan2(to.0 - me.x, to.1 - me.y);
    let off = turn_diff(me.hull, want).abs();
    let drive = if off < 150 {
        1000
    } else if off < 450 {
        400
    } else {
        0
    };
    (want, drive)
}

/// Where to aim at a target moving in a straight line: the shell's travel time, iterated three times.
fn lead(rules: &Rules, me: &MeView, e: &EnemyView) -> i32 {
    let v = along(e.speed, e.hull);
    let mut p = (e.x, e.y);
    for _ in 0..3 {
        let d = (isqrt(dist2((me.x, me.y), p)) - rules.muzzle).max(0);
        let t = d / rules.shell_speed;
        p = (e.x + v.0 * t, e.y + v.1 * t);
    }
    atan2(p.0 - me.x, p.1 - me.y)
}

/// True when the zone will have the point outside it `ahead` ticks from now.
fn zone_soon(rules: &Rules, tick: u32, ahead: u32, p: (i64, i64), margin: i64) -> bool {
    let [x1, y1, x2, y2] = rules.zone_at(tick + ahead);
    p.0 < x1 + margin || p.0 > x2 - margin || p.1 < y1 + margin || p.1 > y2 - margin
}

/// The middle tile it heads for once the zone closes (west of the centre block, in its own frame).
const MIDDLE: (i64, i64) = (18, 12);

#[derive(Default)]
pub struct Sentry {
    game: Option<Game>,
    paths: Paths,
}

impl Controller for Sentry {
    fn name(&self) -> String {
        "sentry".into()
    }
    fn setup(&mut self, game: &Game) -> Reply {
        self.game = Some(game.clone());
        Reply::ok(Orders::default())
    }
    fn tick(&mut self, v: &View) -> Reply {
        let g = self.game.as_ref().expect("setup ran");
        let me = &v.me;
        let mut o = Orders::default();
        if zone_soon(&g.rules, v.tick, 80, (me.x, me.y), 1000) {
            let next = self.paths.toward(&g.map, tile_of(me.x, me.y), MIDDLE);
            let (body, drive) = steer(me, centre(next));
            o.body = Some(body);
            o.drive = Some(drive);
        }
        match &v.enemy {
            Some(e) => {
                let aim = atan2(e.x - me.x, e.y - me.y);
                o.turret = Some(aim);
                o.fire = turn_diff(me.turret, aim).abs() <= 20;
            }
            None => o.turret = Some(atan2(g.enemy_start.0 - me.x, g.enemy_start.1 - me.y)),
        }
        Reply::ok(o)
    }
}

#[derive(Default)]
pub struct Seeker {
    game: Option<Game>,
    paths: Paths,
    last_seen: Option<(i64, i64, u32)>,
    searched_start: bool,
    unstick: u32,
}

impl Controller for Seeker {
    fn name(&self) -> String {
        "seeker".into()
    }
    fn setup(&mut self, game: &Game) -> Reply {
        self.game = Some(game.clone());
        Reply::ok(Orders::default())
    }
    fn tick(&mut self, v: &View) -> Reply {
        let g = self.game.as_ref().expect("setup ran");
        let rules = &g.rules;
        let me = &v.me;
        let here = tile_of(me.x, me.y);
        let mut o = Orders::default();
        if v.last.contains(&Happening::StoppedByWall) || v.last.contains(&Happening::StoppedByTank) {
            self.unstick = 12;
        }
        if let Some(e) = &v.enemy {
            self.last_seen = Some((e.x, e.y, v.tick));
        }
        // Where to go.
        let closing = v.tick + 150 >= rules.zone_start;
        let goal = if closing {
            Some(MIDDLE)
        } else if let Some(e) = &v.enemy {
            let d = isqrt(dist2((me.x, me.y), (e.x, e.y)));
            if d > 10 * TILE {
                Some(tile_of(e.x, e.y))
            } else {
                None // in range: strafe
            }
        } else if let Some((x, y, t)) = self.last_seen.filter(|s| v.tick < s.2 + 300) {
            let _ = t;
            Some(tile_of(x, y))
        } else if !self.searched_start {
            let s = tile_of(g.enemy_start.0, g.enemy_start.1);
            if here == s {
                self.searched_start = true;
            }
            Some(s)
        } else {
            Some(MIDDLE)
        };
        if let Some(goal) = goal {
            let next = self.paths.toward(&g.map, here, goal);
            let target = if next == here { centre(goal) } else { centre(next) };
            let (body, drive) = steer(me, target);
            o.body = Some(body);
            o.drive = Some(if here == goal && dist2((me.x, me.y), target) < 200 * 200 { 0 } else { drive });
        } else if let Some(e) = &v.enemy {
            // Broadside to the enemy, back and forth every 50 ticks; back off when closer than 6 tiles.
            let to_enemy = atan2(e.x - me.x, e.y - me.y);
            let d = isqrt(dist2((me.x, me.y), (e.x, e.y)));
            if d < 6 * TILE {
                o.body = Some(to_enemy);
                o.drive = Some(-1000);
            } else {
                o.body = Some(to_enemy + 900);
                o.drive = Some(if (v.tick / 50) % 2 == 0 { 1000 } else { -1000 });
            }
        }
        if self.unstick > 0 {
            self.unstick -= 1;
            o.drive = Some(if self.unstick > 6 { -1000 } else { 0 });
            o.body = Some(me.hull + 450);
        }
        // Aim and fire.
        match &v.enemy {
            Some(e) => {
                let aim = lead(rules, me, e);
                o.turret = Some(aim);
                o.fire = turn_diff(me.turret, aim).abs() <= 15;
                o.marks.push(Mark { x: e.x, y: e.y, text: "target".into() });
            }
            None => {
                o.turret = Some(match self.last_seen {
                    Some((x, y, _)) => atan2(x - me.x, y - me.y),
                    None => o.body.unwrap_or(me.hull),
                });
            }
        }
        Reply::ok(o)
    }
}

/// Random orders, including out-of-range values, for fuzzing. Seeded from the game's seed.
#[derive(Default)]
pub struct Chaos {
    rng: Option<Rng>,
}

impl Controller for Chaos {
    fn name(&self) -> String {
        "chaos".into()
    }
    fn setup(&mut self, game: &Game) -> Reply {
        self.rng = Some(Rng::new(game.seed));
        Reply::ok(Orders::default())
    }
    fn tick(&mut self, _v: &View) -> Reply {
        let r = self.rng.as_mut().expect("setup ran");
        let mut o = Orders::default();
        if r.chance(9, 10) {
            o.drive = Some(r.range(-1500, 1500));
        }
        if r.chance(1, 2) {
            o.body = Some(r.range(-8000, 8000) as i32);
        }
        if r.chance(1, 2) {
            o.turret = Some(r.range(-8000, 8000) as i32);
        }
        o.fire = r.chance(1, 3);
        for _ in 0..r.range(0, 6) {
            o.marks.push(Mark { x: r.range(-5000, 45000), y: r.range(-5000, 30000), text: "?".into() });
        }
        let mut rep = Reply::ok(o);
        match r.range(0, 40) {
            0 => {
                rep.outcome = Outcome::Error;
                rep.error = Some("chaos threw".into());
            }
            1 => rep.outcome = Outcome::OutOfOps,
            2 => rep.outcome = Outcome::Restart,
            3 => rep.log.push("x".repeat(r.range(1, 3000) as usize)),
            _ => {}
        }
        rep
    }
}
