//! `arena view`: the exact `view` a tank's script got at tick T, rebuilt from its record (replay.json and orders.csv).
//! The view at tick T is the state after tick T-1 (the starts for tick 0), seen from that tank: the enemy only when in
//! sight, the shells in sight, the zone, its ops last tick, and what happened to it last tick. tests/arena.rs checks
//! the rebuilt view against the one the engine gave the script, tick by tick.

use serde_json::Value;

use crate::api::{EnemyView, Happening, MeView, ShellView, View};
use crate::geom::sight;
use crate::load;
use crate::trig::along;

/// The view of tank `who` (`me`, `enemy`, `west` or `east`, as the record names its tanks) at tick `t`.
pub fn view_at(replay: &Value, orders_csv: &str, who: &str, t: u32) -> Result<View, String> {
    let (map, rules) = load::map(replay.get("map").ok_or("replay.json: map missing")?)?;
    let tanks: Vec<String> = replay["tanks"].as_array().ok_or("replay.json: tanks missing")?.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    let k = tanks.iter().position(|n| n == who).ok_or(format!("this record's tanks are {}", tanks.join(" and ")))?;
    let ticks = replay["ticks"].as_array().ok_or("replay.json: ticks missing")?;
    if t as usize >= ticks.len() {
        return Err(format!("the round has ticks 0-{}", ticks.len().saturating_sub(1)));
    }
    // which start each tank had: the side of `me` is in the summary; a neutral record lists west first
    let side_of_first = match replay["summary"]["side"].as_str() {
        Some(s) => s.to_string(),
        None => "west".to_string(),
    };
    let west_first = side_of_first == "west";
    let start = |idx: usize| -> MeView {
        let slot = if west_first { idx } else { 1 - idx };
        let (x, y) = map.starts[slot];
        let h = if slot == 0 { 0 } else { 1800 };
        MeView { x, y, hull: h, speed: 0, turret: h, armour: rules.armour, reload: 0 }
    };
    let state = |idx: usize| -> Result<MeView, String> {
        if t == 0 {
            return Ok(start(idx));
        }
        let row = &ticks[(t - 1) as usize];
        let b = 1 + idx * 7;
        let n = |i: usize| load::milli(&row[b + i], "tick row");
        Ok(MeView {
            x: n(0)?,
            y: n(1)?,
            hull: load::deci(&row[b + 2], "hull")? as i32,
            speed: n(3)?,
            turret: load::deci(&row[b + 4], "turret")? as i32,
            armour: load::int(&row[b + 5], "armour")? as i32,
            reload: load::int(&row[b + 6], "reload")? as i32,
        })
    };
    let me = state(k)?;
    let en = state(1 - k)?;
    let sees = if t == 0 { sight(&map, (me.x, me.y), (en.x, en.y)) } else { ticks[(t - 1) as usize][15].as_u64() == Some(1) };

    let mut shells = vec![];
    for s in replay["shells"].as_array().ok_or("replay.json: shells missing")? {
        let fired = s["fired"].as_u64().unwrap_or(u64::MAX) as u32;
        let ended = s["ended"].as_u64().map(|e| e as u32);
        if t == 0 || fired > t - 1 || ended.is_some_and(|e| e < t) {
            continue;
        }
        let heading = load::deci(&s["heading"], "heading")? as i32;
        let (dx, dy) = along(rules.shell_speed * (t - 1 - fired) as i64, heading);
        let (x, y) = (load::milli(&s["x"], "x")? + dx, load::milli(&s["y"], "y")? + dy);
        if sight(&map, (me.x, me.y), (x, y)) {
            shells.push(ShellView { x, y, heading, mine: s["owner"].as_str() == Some(who) });
        }
    }

    // ops and outcome of tick t-1 from orders.csv (this tank's own rows)
    let mut ops = 0;
    let mut last = vec![];
    if t > 0 {
        let mut lines = orders_csv.lines();
        let head: Vec<&str> = lines.next().unwrap_or("").split(',').collect();
        let col = |name: &str| head.iter().position(|h| *h == name);
        let (ct, cops, cout, ctank) = (col("tick").ok_or("orders.csv: no tick column")?, col("ops").ok_or("orders.csv: no ops")?, col("outcome").ok_or("orders.csv: no outcome")?, col("tank"));
        let mine = |f: &[&str]| match ctank {
            Some(c) => f.get(c) == Some(&who),
            None => who == "me",
        };
        let mut found = false;
        for line in lines {
            let f: Vec<&str> = line.split(',').collect();
            if f.get(ct).and_then(|v| v.parse::<u32>().ok()) == Some(t - 1) && mine(&f) {
                ops = f.get(cops).and_then(|v| v.parse().ok()).unwrap_or(0);
                if f.get(cout) != Some(&"ok") {
                    last.push(Happening::ScriptFailed);
                }
                found = true;
                break;
            }
        }
        if !found {
            return Err(format!("orders.csv has no row for {who} at tick {} (a side's record has only its own orders)", t - 1));
        }
        for e in replay["events"].as_array().ok_or("replay.json: events missing")? {
            if e["tick"].as_u64() != Some((t - 1) as u64) {
                continue;
            }
            let tank = e["tank"].as_str();
            match e["type"].as_str().unwrap_or("") {
                "hit" if tank == Some(who) => last.push(Happening::Hit {
                    damage: load::int(&e["damage"], "damage")? as i32,
                    heading: load::deci(&e["heading"], "heading")? as i32,
                }),
                "hit" if e["by"].as_str() == Some(who) => last.push(Happening::ShellHit),
                "burst" if tank == Some(who) => last.push(Happening::ShellBurst { x: load::milli(&e["x"], "x")?, y: load::milli(&e["y"], "y")? }),
                "bump" if tank == Some(who) => last.push(if e["by"].as_str() == Some("tank") { Happening::StoppedByTank } else { Happening::StoppedByWall }),
                "zone" if tank == Some(who) => last.push(Happening::Zone { damage: load::int(&e["damage"], "damage")? as i32 }),
                _ => {}
            }
        }
    }
    Ok(View {
        tick: t,
        me: me.clone(),
        enemy: sees.then(|| EnemyView { x: en.x, y: en.y, hull: en.hull, speed: en.speed, turret: en.turret, armour: en.armour }),
        shells,
        zone: rules.zone_at(t.saturating_sub(1)),
        ops,
        last,
    })
}
