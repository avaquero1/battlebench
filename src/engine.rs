//! One battle: the tick of design 1.5 in integers, and everything the record needs.

use crate::api::*;
use crate::geom::{circle_hits_wall, dist2, sight};
use crate::map::Map;
use crate::rng::derive;
use crate::rules::Rules;
use crate::trig::{along, norm, turn_diff};

pub const SIDES: [&str; 2] = ["west", "east"];
const LOG_BYTES: usize = 64 * 1024;
const MARKS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tank {
    pub x: i64,
    pub y: i64,
    pub hull: i32,
    pub speed: i64,
    pub turret: i32,
    pub armour: i32,
    pub reload: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellRec {
    pub id: u32,
    pub owner: usize,
    pub fired: u32,
    pub x: i64, // where it appeared (the muzzle)
    pub y: i64,
    pub heading: i32,
    pub flown: i64, // milli flown so far
    pub ended: Option<u32>,
    pub end_x: i64,
    pub end_y: i64,
    pub how: &'static str, // "wall", "tank", or "flying" when the round ended first
    pub hit: Option<usize>,
    pub damage: i32,
}

impl ShellRec {
    /// Its centre after flying `flown` milli. Computed from the muzzle, never added up, so the path is an exact line.
    pub fn at(&self, flown: i64) -> (i64, i64) {
        let (dx, dy) = along(flown, self.heading);
        (self.x + dx, self.y + dy)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ev {
    Fired { tank: usize, shell: u32, x: i64, y: i64, heading: i32 },
    Hit { tank: usize, by: usize, shell: u32, x: i64, y: i64, heading: i32, damage: i32, armour: i32 },
    Burst { tank: usize, shell: u32, x: i64, y: i64 },
    Bump { tank: usize, by: &'static str },
    Sight { seen: bool },
    Zone { tank: usize, damage: i32, armour: i32 },
    Error { tank: usize, outcome: Outcome, message: String },
    Warning { tank: usize, message: String },
    Destroyed { tank: usize },
    End { winner: Option<usize>, how: &'static str, armour: [i32; 2], margin: i32 },
}

impl Ev {
    /// The tank an event is private to (a script's own errors), if any.
    pub fn private_to(&self) -> Option<usize> {
        match self {
            Ev::Error { tank, .. } | Ev::Warning { tank, .. } => Some(*tank),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub tick: u32,
    pub ev: Ev,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderRow {
    pub tick: u32,
    pub tank: usize,
    pub drive: i64,
    pub body: Option<i32>,
    pub turret: Option<i32>,
    pub fire: bool,
    pub ops: u64,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickRow {
    pub tick: u32,
    pub tanks: [Tank; 2],
    pub sees: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundResult {
    pub winner: Option<usize>,
    pub how: &'static str, // "destroyed", "both-destroyed", "time"
    pub ticks: u32,        // ticks played
    pub armour: [i32; 2],
    pub margin: i32,
}

/// Who played, where and with which seed: enough to play the battle again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub bots: [String; 2],
    pub seed: u64,
    pub round: u32,
    pub score: [u32; 2], // match score before this round, [west, east]
    /// The match's number of rounds when this is a match round (the side summary then gives the score after it and
    /// the next round's side); 0 for a practice or a stand-alone battle.
    pub rounds: u32,
    /// Battle b of the round's `battles` when a match round is several battles (`battles` > 1); 0 and 0 otherwise.
    /// Then the side summary leaves the match score to the round's own summary.
    pub battle: u32,
    pub battles: u32,
}

/// Everything a battle produced. The record writer turns it into files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub meta: Meta,
    pub rules: Rules,
    pub map: Map,
    pub ticks: Vec<TickRow>,
    pub shells: Vec<ShellRec>,
    pub events: Vec<Event>,
    pub orders: Vec<OrderRow>,
    pub logs: Vec<(u32, usize, String)>,
    pub log_dropped: [u32; 2],
    pub marks: Vec<(u32, usize, Mark)>,
    pub result: Option<RoundResult>,
}

pub struct Battle {
    pub rules: Rules,
    ctrls: [Box<dyn Controller>; 2],
    tanks: [Tank; 2],
    live: Vec<usize>, // indices of flying shells in rec.shells
    tick: u32,
    sees: bool,
    last: [Vec<Happening>; 2],
    last_ops: [u64; 2],
    log_bytes: [usize; 2],
    pub rec: Record,
}

impl Battle {
    /// A battle whose tanks' Math.random seeds come from the round's seed and their side.
    pub fn new(rules: &Rules, map: &Map, ctrls: [Box<dyn Controller>; 2], seed: u64, round: u32, score: [u32; 2]) -> Battle {
        let seeds = [derive(seed, SIDES[0]), derive(seed, SIDES[1])];
        Battle::with_seeds(rules, map, ctrls, seed, seeds, round, score)
    }

    /// The same with the tanks' seeds given (the mirror test swaps them with the sides).
    pub fn with_seeds(rules: &Rules, map: &Map, ctrls: [Box<dyn Controller>; 2], seed: u64, seeds: [u64; 2], round: u32, score: [u32; 2]) -> Battle {
        let start = |slot: usize| Tank {
            x: map.starts[slot].0,
            y: map.starts[slot].1,
            hull: if slot == 0 { 0 } else { 1800 },
            speed: 0,
            turret: if slot == 0 { 0 } else { 1800 },
            armour: rules.armour,
            reload: 0,
        };
        let bots = [ctrls[0].name(), ctrls[1].name()];
        let mut b = Battle {
            rules: rules.clone(),
            ctrls,
            tanks: [start(0), start(1)],
            live: vec![],
            tick: 0,
            sees: sight(map, map.starts[0], map.starts[1]),
            last: [vec![], vec![]],
            last_ops: [0, 0],
            log_bytes: [0, 0],
            rec: Record {
                meta: Meta { bots, seed, round, score, rounds: 0, battle: 0, battles: 0 },
                rules: rules.clone(),
                map: map.clone(),
                ticks: vec![],
                shells: vec![],
                events: vec![],
                orders: vec![],
                logs: vec![],
                log_dropped: [0, 0],
                marks: vec![],
                result: None,
            },
        };
        for slot in 0..2 {
            let game = Game {
                rules: rules.clone(),
                map: map.clone(),
                side: SIDES[slot],
                me_start: map.starts[slot],
                enemy_start: map.starts[1 - slot],
                round,
                score: [score[slot], score[1 - slot]],
                seed: seeds[slot],
            };
            let r = b.ctrls[slot].setup(&game);
            b.take_reply_extras(slot, &r, 0);
        }
        b
    }

    /// Plays to the end and returns the record.
    pub fn run(mut self) -> Record {
        while self.rec.result.is_none() {
            self.step();
        }
        self.rec
    }

    fn view(&self, slot: usize) -> View {
        let (me, en) = (&self.tanks[slot], &self.tanks[1 - slot]);
        let map = &self.rec.map;
        let shells = self
            .live
            .iter()
            .map(|&i| &self.rec.shells[i])
            .filter_map(|s| {
                let (x, y) = s.at(s.flown);
                sight(map, (me.x, me.y), (x, y)).then_some(ShellView { x, y, heading: s.heading, mine: s.owner == slot })
            })
            .collect();
        View {
            tick: self.tick,
            me: MeView { x: me.x, y: me.y, hull: me.hull, speed: me.speed, turret: me.turret, armour: me.armour, reload: me.reload },
            enemy: self.sees.then(|| EnemyView { x: en.x, y: en.y, hull: en.hull, speed: en.speed, turret: en.turret, armour: en.armour }),
            shells,
            zone: self.rules.zone_at(self.tick.saturating_sub(1)),
            ops: self.last_ops[slot],
            last: self.last[slot].clone(),
        }
    }

    fn take_reply_extras(&mut self, slot: usize, r: &Reply, tick: u32) {
        for line in &r.log {
            if self.log_bytes[slot] + line.len() + 1 > LOG_BYTES {
                self.rec.log_dropped[slot] += 1;
            } else {
                self.log_bytes[slot] += line.len() + 1;
                self.rec.logs.push((tick, slot, line.clone()));
            }
        }
        self.rec.log_dropped[slot] += r.log_dropped;
        for w in &r.warnings {
            self.rec.events.push(Event { tick, ev: Ev::Warning { tank: slot, message: w.clone() } });
        }
        // a dead script's later ticks are not errors of their own (its death was recorded once)
        if r.outcome != Outcome::Ok && !(r.outcome == Outcome::Dead && r.error.is_none()) {
            let message = r.error.clone().unwrap_or_default();
            self.rec.events.push(Event { tick, ev: Ev::Error { tank: slot, outcome: r.outcome, message } });
        }
    }

    fn push(&mut self, ev: Ev) {
        self.rec.events.push(Event { tick: self.tick, ev });
    }

    /// One tick, in the order of design 1.5.
    pub fn step(&mut self) {
        assert!(self.rec.result.is_none(), "the round is over");
        let rules = self.rules.clone();
        let t = self.tick;
        let mut happen: [Vec<Happening>; 2] = [vec![], vec![]];

        // 1. Both scripts get the state at the start of the tick and return their orders.
        let views = [self.view(0), self.view(1)];
        let mut orders: [Orders; 2] = [Orders::default(), Orders::default()];
        for slot in 0..2 {
            let r = self.ctrls[slot].tick(&views[slot]);
            self.take_reply_extras(slot, &r, t);
            self.last_ops[slot] = r.ops;
            if r.outcome == Outcome::Ok {
                orders[slot] = r.orders.clone();
            } else {
                happen[slot].push(Happening::ScriptFailed);
            }
            let o = &mut orders[slot];
            o.drive = o.drive.map(|d| d.clamp(-1000, 1000));
            o.body = o.body.map(norm);
            o.turret = o.turret.map(norm);
            for m in o.marks.drain(..).take(MARKS) {
                self.rec.marks.push((t, slot, m));
            }
            self.rec.orders.push(OrderRow {
                tick: t,
                tank: slot,
                drive: o.drive.unwrap_or(0),
                body: o.body,
                turret: o.turret,
                fire: o.fire,
                ops: r.ops,
                outcome: r.outcome,
            });
        }

        // 2. Hulls and turrets turn.
        for (tank, o) in self.tanks.iter_mut().zip(orders.iter()) {
            if let Some(b) = o.body {
                tank.hull = norm(tank.hull + turn_diff(tank.hull, b).clamp(-rules.hull_turn, rules.hull_turn));
            }
            if let Some(tu) = o.turret {
                tank.turret = norm(tank.turret + turn_diff(tank.turret, tu).clamp(-rules.turret_turn, rules.turret_turn));
            }
        }

        // 3. Speeds change toward the target speed.
        for (tank, o) in self.tanks.iter_mut().zip(orders.iter()) {
            let d = o.drive.unwrap_or(0);
            let target = if d >= 0 { d * rules.speed_ahead / 1000 } else { d * rules.speed_reverse / 1000 };
            let cur = tank.speed;
            let speeding_up = (cur == 0 || cur.signum() == target.signum()) && target.abs() > cur.abs();
            let rate = if speeding_up { rules.accel } else { rules.decel };
            tank.speed = cur + (target - cur).clamp(-rate, rate);
        }

        // 4. Tanks move, sliding along walls.
        let old: [(i64, i64); 2] = [(self.tanks[0].x, self.tanks[0].y), (self.tanks[1].x, self.tanks[1].y)];
        let r = rules.tank_radius;
        for slot in 0..2 {
            let tank = &mut self.tanks[slot];
            if tank.speed == 0 {
                continue;
            }
            let (dx, dy) = along(tank.speed, tank.hull);
            let map = &self.rec.map;
            let free = |x: i64, y: i64| !circle_hits_wall(map, x, y, r);
            if free(tank.x + dx, tank.y + dy) {
                (tank.x, tank.y) = (tank.x + dx, tank.y + dy);
            } else if dx != 0 && free(tank.x + dx, tank.y) {
                tank.x += dx;
            } else if dy != 0 && free(tank.x, tank.y + dy) {
                tank.y += dy;
            } else {
                tank.speed = 0;
                happen[slot].push(Happening::StoppedByWall);
                self.rec.events.push(Event { tick: t, ev: Ev::Bump { tank: slot, by: "wall" } });
            }
        }

        // 5. Tanks that would overlap both stay where they were.
        let (p0, p1) = ((self.tanks[0].x, self.tanks[0].y), (self.tanks[1].x, self.tanks[1].y));
        if dist2(p0, p1) < (2 * r) * (2 * r) {
            for slot in 0..2 {
                (self.tanks[slot].x, self.tanks[slot].y) = old[slot];
                self.tanks[slot].speed = 0;
                happen[slot].push(Happening::StoppedByTank);
                self.push(Ev::Bump { tank: slot, by: "tank" });
            }
        }

        // 6. Guns. A new shell is checked once where it appears.
        let mut hits: Vec<(usize, usize)> = vec![]; // (shell index, tank hit)
        let mut fresh = vec![];
        for slot in 0..2 {
            if !(orders[slot].fire && self.tanks[slot].reload == 0) {
                continue;
            }
            let tank = &mut self.tanks[slot];
            tank.reload = rules.reload;
            let (mx, my) = along(rules.muzzle, tank.turret);
            let id = self.rec.shells.len() as u32;
            self.rec.shells.push(ShellRec {
                id,
                owner: slot,
                fired: t,
                x: tank.x + mx,
                y: tank.y + my,
                heading: tank.turret,
                flown: 0,
                ended: None,
                end_x: 0,
                end_y: 0,
                how: "flying",
                hit: None,
                damage: 0,
            });
            let s = &self.rec.shells[id as usize];
            let ev = Ev::Fired { tank: slot, shell: id, x: s.x, y: s.y, heading: s.heading };
            self.push(ev);
            fresh.push(id as usize);
        }
        // 7. Shells that were already flying move, in sub-steps; then the new ones are checked where they appear.
        let flying: Vec<usize> = self.live.clone();
        let mut still = vec![];
        let reach = rules.tank_radius + rules.shell_radius; // centres closer than this touch
        for (i, moving) in flying.iter().map(|&i| (i, true)).chain(fresh.iter().map(|&i| (i, false))) {
            let steps = if moving { rules.shell_substeps } else { 1 };
            let mut end = None;
            for _ in 0..steps {
                let s = &mut self.rec.shells[i];
                if moving {
                    s.flown += rules.shell_speed / rules.shell_substeps;
                }
                let p = s.at(s.flown);
                let target = 1 - s.owner;
                let tp = (self.tanks[target].x, self.tanks[target].y);
                if dist2(p, tp) < reach * reach {
                    end = Some((p, "tank"));
                    break;
                }
                if circle_hits_wall(&self.rec.map, p.0, p.1, rules.shell_radius) {
                    end = Some((p, "wall"));
                    break;
                }
            }
            match end {
                None => still.push(i),
                Some((p, how)) => {
                    let s = &mut self.rec.shells[i];
                    s.ended = Some(t);
                    (s.end_x, s.end_y) = p;
                    s.how = how;
                    if how == "tank" {
                        s.hit = Some(1 - s.owner);
                        s.damage = rules.damage;
                        hits.push((i, 1 - s.owner));
                    } else {
                        let (owner, id) = (s.owner, s.id);
                        happen[owner].push(Happening::ShellBurst { x: p.0, y: p.1 });
                        self.push(Ev::Burst { tank: owner, shell: id, x: p.0, y: p.1 });
                    }
                }
            }
        }
        still.sort_unstable();
        self.live = still;

        // 8. Damage: hits, then the zone.
        for (i, target) in hits {
            let s = self.rec.shells[i].clone();
            self.tanks[target].armour -= rules.damage;
            happen[target].push(Happening::Hit { damage: rules.damage, heading: s.heading });
            happen[s.owner].push(Happening::ShellHit);
            let armour = self.tanks[target].armour.max(0);
            self.push(Ev::Hit { tank: target, by: s.owner, shell: s.id, x: s.end_x, y: s.end_y, heading: s.heading, damage: rules.damage, armour });
        }
        let [x1, y1, x2, y2] = rules.zone_at(t);
        for slot in 0..2 {
            let tank = &mut self.tanks[slot];
            if tank.x < x1 || tank.x > x2 || tank.y < y1 || tank.y > y2 {
                tank.armour -= rules.zone_damage;
                let armour = tank.armour.max(0);
                happen[slot].push(Happening::Zone { damage: rules.zone_damage });
                self.push(Ev::Zone { tank: slot, damage: rules.zone_damage, armour });
            }
        }
        for tank in self.tanks.iter_mut() {
            tank.armour = tank.armour.max(0);
        }

        // Sight at the end of the tick, and the gun's countdown.
        let sees = sight(&self.rec.map, (self.tanks[0].x, self.tanks[0].y), (self.tanks[1].x, self.tanks[1].y));
        if sees != self.sees {
            self.sees = sees;
            self.push(Ev::Sight { seen: sees });
        }
        for tank in self.tanks.iter_mut() {
            tank.reload = (tank.reload - 1).max(0);
        }
        self.rec.ticks.push(TickRow { tick: t, tanks: self.tanks.clone(), sees });
        self.last = happen;

        // 9. Destroyed tanks, and the time limit.
        let dead = [self.tanks[0].armour == 0, self.tanks[1].armour == 0];
        for slot in 0..2 {
            if dead[slot] {
                self.push(Ev::Destroyed { tank: slot });
            }
        }
        let armour = [self.tanks[0].armour, self.tanks[1].armour];
        let result = match dead {
            [true, true] => Some((None, "both-destroyed")),
            [true, false] => Some((Some(1), "destroyed")),
            [false, true] => Some((Some(0), "destroyed")),
            _ if t + 1 >= rules.max_ticks => Some((
                match armour[0].cmp(&armour[1]) {
                    std::cmp::Ordering::Greater => Some(0),
                    std::cmp::Ordering::Less => Some(1),
                    _ => None,
                },
                "time",
            )),
            _ => None,
        };
        self.tick += 1;
        if let Some((winner, how)) = result {
            let margin = (armour[0] - armour[1]).abs();
            self.rec.events.push(Event { tick: t, ev: Ev::End { winner, how, armour, margin } });
            self.rec.result = Some(RoundResult { winner, how, ticks: t + 1, armour, margin });
        }
    }
}

/// Plays one battle between two named Rust bots.
pub fn play(rules: &Rules, map: &Map, bots: [&str; 2], seed: u64, round: u32) -> Result<Record, String> {
    let mk = |n: &str| crate::bots::by_name(n).ok_or_else(|| format!("unknown bot {n:?} (have: {})", crate::bots::NAMES.join(", ")));
    Ok(Battle::new(rules, map, [mk(bots[0])?, mk(bots[1])?], seed, round, [0, 0]).run())
}
