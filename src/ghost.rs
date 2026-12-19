//! `arena ghost`: an opponent that drives the enemy's recorded path from a played round and fires at the recorded ticks
//! and headings (design 4.6). It doesn't react. Its orders are the recorded hull heading, speed and turret of each
//! tick, so on the same map it follows the path exactly while nothing gets in its way; once it is pushed off the path
//! (a bump), it drives toward the recorded spot 10 ticks ahead until it is back on it.

use std::collections::HashSet;

use serde_json::Value;

use crate::api::*;
use crate::geom::dist2;
use crate::load;
use crate::rules::Rules;
use crate::trig::atan2;

#[derive(Clone, Debug)]
struct Pose {
    x: i64,
    y: i64,
    hull: i32,
    speed: i64,
    turret: i32,
}

pub struct Ghost {
    path: Vec<Pose>, // the enemy's state after each tick of the round
    fire: HashSet<u32>,
    rules: Rules,
}

impl Ghost {
    /// From a side's round record (replay.json): the tank named `enemy`.
    pub fn from_replay(replay: &Value) -> Result<Ghost, String> {
        let (_, rules) = load::map_bb1(replay.get("map").ok_or("replay.json: map missing")?)?;
        let tanks: Vec<&str> = replay["tanks"].as_array().ok_or("replay.json: tanks missing")?.iter().filter_map(|v| v.as_str()).collect();
        let k = tanks.iter().position(|n| *n == "enemy").ok_or("a ghost needs a side's round record (tanks me and enemy)")?;
        let mut path = vec![];
        for row in replay["ticks"].as_array().ok_or("replay.json: ticks missing")? {
            let b = 1 + k * 7;
            path.push(Pose {
                x: load::milli(&row[b], "x")?,
                y: load::milli(&row[b + 1], "y")?,
                hull: load::deci(&row[b + 2], "hull")? as i32,
                speed: load::milli(&row[b + 3], "speed")?,
                turret: load::deci(&row[b + 4], "turret")? as i32,
            });
        }
        let fire = replay["shells"].as_array().ok_or("replay.json: shells missing")?.iter().filter(|s| s["owner"].as_str() == Some("enemy")).filter_map(|s| s["fired"].as_u64()).map(|t| t as u32).collect();
        Ok(Ghost { path, fire, rules })
    }

    fn drive_for(&self, speed: i64) -> i64 {
        if speed >= 0 {
            speed * 1000 / self.rules.speed_ahead
        } else {
            speed * 1000 / self.rules.speed_reverse
        }
    }
}

impl Controller for Ghost {
    fn name(&self) -> String {
        "ghost".into()
    }
    fn setup(&mut self, _game: &Game) -> Reply {
        Reply::ok(Orders::default())
    }
    fn tick(&mut self, v: &View) -> Reply {
        let t = v.tick as usize;
        let Some(goal) = self.path.get(t) else {
            return Reply::ok(Orders::default()); // the recorded round was over by now: the ghost stands
        };
        let on_path = t == 0 || {
            let p = &self.path[t - 1];
            (p.x, p.y) == (v.me.x, v.me.y)
        };
        let mut o = Orders { turret: Some(goal.turret), fire: self.fire.contains(&v.tick), ..Orders::default() };
        if on_path {
            o.body = Some(goal.hull);
            o.drive = Some(self.drive_for(goal.speed));
        } else {
            let ahead = &self.path[(t + 10).min(self.path.len() - 1)];
            let (dx, dy) = (ahead.x - v.me.x, ahead.y - v.me.y);
            o.body = Some(atan2(dx, dy));
            o.drive = Some(if dist2((0, 0), (dx, dy)) > 200 * 200 { 1000 } else { self.drive_for(goal.speed) });
        }
        Reply::ok(o)
    }
}
