//! What a controller (a Rust test bot or a JS script in the sandbox) gets each tick and returns, in integers.
//! Positions in milli (thousandths of a tile), headings in tenths of a degree, drive in thousandths (-1000..=1000).

use crate::map::Map;
use crate::rules::Rules;
use crate::trig::{norm, HALF};

/// What `setup(game)` gets, once per round.
#[derive(Clone, Debug)]
pub struct Game {
    pub rules: Rules,
    pub map: Map,
    pub side: &'static str, // "west" or "east": which start this tank has
    pub me_start: (i64, i64),
    pub enemy_start: (i64, i64),
    pub round: u32,
    pub score: [u32; 2], // [mine, the enemy's]
    pub seed: u64,       // this tank's Math.random seed for the round
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeView {
    pub x: i64,
    pub y: i64,
    pub hull: i32,
    pub speed: i64,
    pub turret: i32,
    pub armour: i32,
    pub reload: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnemyView {
    pub x: i64,
    pub y: i64,
    pub hull: i32,
    pub speed: i64,
    pub turret: i32,
    pub armour: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellView {
    pub x: i64,
    pub y: i64,
    pub heading: i32,
    pub mine: bool,
}

/// What happened to the tank last tick (1.10, last row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Happening {
    Hit { damage: i32, heading: i32 },
    ShellHit,
    ShellBurst { x: i64, y: i64 },
    StoppedByWall,
    StoppedByTank,
    Zone { damage: i32 },
    ScriptFailed,
}

/// What `tick(view)` gets: the state at the start of the tick.
#[derive(Clone, Debug)]
pub struct View {
    pub tick: u32,
    pub me: MeView,
    pub enemy: Option<EnemyView>,
    pub shells: Vec<ShellView>,
    pub zone: [i64; 4],
    pub ops: u64, // ops the script used last tick
    pub last: Vec<Happening>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub x: i64,
    pub y: i64,
    pub text: String,
}

/// The orders of 1.4. `None` = the default (drive 0, no turning).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Orders {
    pub drive: Option<i64>,
    pub body: Option<i32>,
    pub turret: Option<i32>,
    pub fire: bool,
    pub marks: Vec<Mark>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Error,
    OutOfOps,
    Restart,
    Dead, // 100 restarts this round: no more orders (design 2.6)
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Error => "error",
            Outcome::OutOfOps => "out-of-ops",
            Outcome::Restart => "restart",
            Outcome::Dead => "dead",
        }
    }
}

/// A controller's answer to `setup` or `tick`. On anything but `Ok` the orders are ignored (2.6).
#[derive(Clone, Debug)]
pub struct Reply {
    pub orders: Orders,
    pub ops: u64,
    pub outcome: Outcome,
    pub error: Option<String>,
    pub warnings: Vec<String>, // bad orders that were ignored
    pub log: Vec<String>,      // console.log lines
    pub log_dropped: u32,      // lines the controller already dropped (the sandbox keeps 64 KiB a round)
    pub memory: u64,           // bytes of the script VM's memory after the call (0 for Rust bots)
}

impl Reply {
    pub fn ok(orders: Orders) -> Reply {
        Reply { orders, ops: 0, outcome: Outcome::Ok, error: None, warnings: vec![], log: vec![], log_dropped: 0, memory: 0 }
    }
}

/// One tank's driver: a Rust test bot, or a JS script in the sandbox (`sandbox::Script`).
pub trait Controller {
    fn name(&self) -> String;
    fn setup(&mut self, game: &Game) -> Reply;
    fn tick(&mut self, view: &View) -> Reply;
}

/// Runs a controller in its own frame: a tank whose start is in the east half sees the arena turned 180°, as if it
/// started west, and its orders are turned back. A bot wrapped like this acts only on positions relative to its own
/// start, which is what the mirror test needs (design 2.2).
pub struct Canonical<C: Controller> {
    inner: C,
    flip: bool,
    w: i64,
    h: i64,
}

impl<C: Controller> Canonical<C> {
    pub fn new(inner: C) -> Canonical<C> {
        Canonical { inner, flip: false, w: 0, h: 0 }
    }
    fn p(&self, x: i64, y: i64) -> (i64, i64) {
        if self.flip {
            (self.w - x, self.h - y)
        } else {
            (x, y)
        }
    }
    fn hd(&self, h: i32) -> i32 {
        if self.flip {
            norm(h + HALF)
        } else {
            h
        }
    }
}

impl<C: Controller> Controller for Canonical<C> {
    fn name(&self) -> String {
        self.inner.name()
    }

    fn setup(&mut self, game: &Game) -> Reply {
        self.w = game.rules.w_milli();
        self.h = game.rules.h_milli();
        let (sx, sy) = game.me_start;
        self.flip = sx * 2 > self.w || (sx * 2 == self.w && sy * 2 > self.h);
        let mut g = game.clone();
        if self.flip {
            g.map = game.map.rotated();
            g.me_start = self.p(game.me_start.0, game.me_start.1);
            g.enemy_start = self.p(game.enemy_start.0, game.enemy_start.1);
        }
        let mut r = self.inner.setup(&g);
        self.fix_orders(&mut r.orders);
        r
    }

    fn tick(&mut self, view: &View) -> Reply {
        let mut v = view.clone();
        if self.flip {
            (v.me.x, v.me.y) = self.p(view.me.x, view.me.y);
            v.me.hull = self.hd(view.me.hull);
            v.me.turret = self.hd(view.me.turret);
            if let Some(e) = v.enemy.as_mut() {
                (e.x, e.y) = self.p(e.x, e.y);
                e.hull = self.hd(e.hull);
                e.turret = self.hd(e.turret);
            }
            for s in v.shells.iter_mut() {
                (s.x, s.y) = self.p(s.x, s.y);
                s.heading = self.hd(s.heading);
            }
            let [x1, y1, x2, y2] = view.zone;
            v.zone = [self.w - x2, self.h - y2, self.w - x1, self.h - y1];
            for h in v.last.iter_mut() {
                match h {
                    Happening::Hit { heading, .. } => *heading = self.hd(*heading),
                    Happening::ShellBurst { x, y } => (*x, *y) = self.p(*x, *y),
                    _ => {}
                }
            }
        }
        let mut r = self.inner.tick(&v);
        self.fix_orders(&mut r.orders);
        r
    }
}

impl<C: Controller> Canonical<C> {
    fn fix_orders(&self, o: &mut Orders) {
        if !self.flip {
            return;
        }
        o.body = o.body.map(|h| self.hd(h));
        o.turret = o.turret.map(|h| self.hd(h));
        for m in o.marks.iter_mut() {
            (m.x, m.y) = self.p(m.x, m.y);
        }
    }
}
