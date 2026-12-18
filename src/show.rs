//! `show`: the text picture of an arena (design 4.6), from a record or a bare map.

use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

use crate::fmt::clock;
use crate::load;
use crate::map::Map;
use crate::rules::{Rules, TILE};
use crate::trig::along;

fn header(w: i64) -> String {
    let mut s = String::from("   ");
    for x in 0..w {
        s.push(if x % 10 == 0 { char::from_digit((x / 10 % 10) as u32, 10).unwrap() } else { ' ' });
    }
    s
}

fn hundredths(v: i64) -> String {
    let c = crate::trig::div_round(v, 10);
    let sign = if c < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", c.abs() / 100, c.abs() % 100)
}

fn zone_text(z: [i64; 4]) -> String {
    let d = |v: i64| crate::fmt::deci(crate::trig::div_round(v, 100));
    format!("zone x {}-{} y {}-{}", d(z[0]), d(z[2]), d(z[1]), d(z[3]))
}

/// The grid with marks laid over it: (x, y, char) in milli, later ones on top.
pub fn grid(map: &Map, zone: Option<[i64; 4]>, marks: &[(i64, i64, char)]) -> String {
    let mut rows: Vec<Vec<char>> = (0..map.height)
        .map(|ty| {
            (0..map.width)
                .map(|tx| {
                    if map.is_wall(tx, ty) {
                        '#'
                    } else if let Some([x1, y1, x2, y2]) = zone {
                        let (cx, cy) = (tx * TILE + 500, ty * TILE + 500);
                        if cx < x1 || cx > x2 || cy < y1 || cy > y2 {
                            ':'
                        } else {
                            '.'
                        }
                    } else {
                        '.'
                    }
                })
                .collect()
        })
        .collect();
    for &(x, y, c) in marks {
        let (tx, ty) = (x.div_euclid(TILE), y.div_euclid(TILE));
        if (0..map.width).contains(&tx) && (0..map.height).contains(&ty) {
            rows[ty as usize][tx as usize] = c;
        }
    }
    let mut s = header(map.width);
    s.push('\n');
    for (y, r) in rows.iter().enumerate() {
        writeln!(s, "{y:>2} {}", r.iter().collect::<String>()).unwrap();
    }
    s
}

pub fn show_map(map: &Map) -> String {
    let marks = [(map.starts[0].0, map.starts[0].1, 'W'), (map.starts[1].0, map.starts[1].1, 'E')];
    let mut s = grid(map, None, &marks);
    s.push_str("# wall  . open  W west start  E east start\n");
    s
}

struct Loaded {
    pov: String,
    names: [String; 2],
    map: Map,
    rules: Rules,
    ticks: Vec<Value>,
    shells: Vec<Value>,
}

fn load(dir: &Path) -> Result<Loaded, String> {
    // a record's folder is read through the host-file rule (src/hostfile.rs); a file named on the command line is the user's own
    if dir.is_dir() {
        load_value(&crate::hostfile::read_host_json(dir, "replay.json")?)
    } else {
        load_value(&load::read_json(dir)?)
    }
}

fn load_value(v: &Value) -> Result<Loaded, String> {
    let (map, rules) = load::map(v.get("map").ok_or("replay: map missing")?)?;
    let tanks = v.get("tanks").and_then(|t| t.as_array()).ok_or("replay: tanks missing")?;
    let name = |i: usize| tanks.get(i).and_then(|t| t.as_str()).unwrap_or("?").to_string();
    Ok(Loaded {
        pov: v.get("pov").and_then(|p| p.as_str()).unwrap_or("neutral").into(),
        names: [name(0), name(1)],
        map,
        rules,
        ticks: v.get("ticks").and_then(|t| t.as_array()).cloned().unwrap_or_default(),
        shells: v.get("shells").and_then(|t| t.as_array()).cloned().unwrap_or_default(),
    })
}

/// The picture of the record in `dir` after tick `t` was played.
fn frame(l: &Loaded, t: u32) -> Result<String, String> {
    let row = l.ticks.iter().find(|r| r[0].as_u64() == Some(t as u64)).ok_or(format!("no tick {t} in the record (it has 0-{})", l.ticks.len().saturating_sub(1)))?;
    let n = |i: usize| -> Result<i64, String> { load::milli(&row[i], "tick row") };
    let tank = |k: usize| -> Result<[i64; 7], String> {
        let b = 1 + k * 7;
        let deg = |v: i64| crate::trig::div_round(v, 1000);
        Ok([n(b)?, n(b + 1)?, deg(n(b + 2)?), n(b + 3)?, deg(n(b + 4)?), deg(n(b + 5)?), deg(n(b + 6)?)])
    };
    let (a, b) = (tank(0)?, tank(1)?);
    let sees = row[15].as_u64() == Some(1);
    let zone = l.rules.zone_at(t);
    let side = l.pov != "neutral";
    let (ca, cb) = if side { ('@', 'E') } else { ('W', 'E') };
    let mut marks = vec![];
    for s in &l.shells {
        let fired = s["fired"].as_u64().unwrap_or(0) as u32;
        let ended = s["ended"].as_u64().map(|e| e as u32);
        if fired > t || ended.is_some_and(|e| e <= t) {
            continue;
        }
        let heading = load::deci(&s["heading"], "heading")? as i32;
        let (dx, dy) = along(l.rules.shell_speed * (t - fired) as i64, heading);
        let (x, y) = (load::milli(&s["x"], "x")? + dx, load::milli(&s["y"], "y")? + dy);
        let c = if s["owner"].as_str() == Some(l.names[0].as_str()) { 'o' } else { 'x' };
        marks.push((x, y, c));
    }
    marks.push((b[0], b[1], cb));
    marks.push((a[0], a[1], ca));
    let mut s = String::new();
    let who_a = if side { "you".to_string() } else { format!("{} W", l.names[0]) };
    writeln!(
        s,
        "tick {t} ({})  {who_a} @ ({}, {}) hull {} turret {} armour {} reload {}",
        clock(t),
        hundredths(a[0]),
        hundredths(a[1]),
        a[2],
        a[4],
        a[5],
        a[6]
    )
    .unwrap();
    let who_b = if side { "enemy E".to_string() } else { format!("{} E", l.names[1]) };
    writeln!(
        s,
        "{who_b} {}({}, {}) hull {} turret {} armour {}   {}",
        if sees { "in sight " } else { "out of sight " },
        hundredths(b[0]),
        hundredths(b[1]),
        b[2],
        b[4],
        b[5],
        zone_text(zone)
    )
    .unwrap();
    s.push_str(&grid(&l.map, Some(zone), &marks));
    Ok(s)
}

pub fn show_record(dir: &Path, from: u32, to: u32, every: u32) -> Result<String, String> {
    show_loaded(&load(dir)?, from, to, every)
}

/// The same from a record's replay.json, already read (the arena service gets the record's files, not a folder).
pub fn show_value(replay: &Value, from: u32, to: u32, every: u32) -> Result<String, String> {
    show_loaded(&load_value(replay)?, from, to, every)
}

fn show_loaded(l: &Loaded, from: u32, to: u32, every: u32) -> Result<String, String> {
    let mut s = String::new();
    let mut t = from;
    while t <= to {
        s.push_str(&frame(l, t)?);
        s.push('\n');
        t += every.max(1);
    }
    let legend = if l.pov != "neutral" {
        "# wall  . open  : outside the zone  @ you  E enemy  o your shell  x enemy shell\n".to_string()
    } else {
        format!("# wall  . open  : outside the zone  W {}  E {}  o {}'s shell  x {}'s shell\n", l.names[0], l.names[1], l.names[0], l.names[1])
    };
    s.push_str(&legend);
    Ok(s)
}
