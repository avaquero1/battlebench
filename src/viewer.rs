//! `battlebench view`: one self-contained replay page per match (design 6), made from the runner's full record.
//!
//! The page carries its own data, fonts, styles and code, so it makes no request at all: the page viewer it opens in is
//! a sandboxed frame that can't fetch files. The match data is packed (`pack`): each tank's position, headings and
//! armour per tick as small integer steps, written as text of 6-bit digits.

use crate::harness::Harness;
use serde_json::{json, Map as JMap, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::hostfile::{host_dir, host_file, open_host_file, read_host_text};
use crate::load::milli;

const TEMPLATE: &str = include_str!("../viewer/match.html");
const CSS: &str = include_str!("../viewer/viewer.css");
const JS: &str = include_str!("../viewer/viewer.js");
/// Added after `JS` on the page of a match that is still being played.
const LIVE_JS: &str = include_str!("../viewer/live.js");
/// Added after `JS` on the page of a match that ended void after it played a round.
const VOID_JS: &str = include_str!("../viewer/void.js");
const GEIST: &[u8] = include_bytes!("../viewer/fonts/Geist.woff2");
const GEIST_MONO: &[u8] = include_bytes!("../viewer/fonts/GeistMono.woff2");
/// Geist's licence, written beside the pages that embed it.
pub const OFL: &str = include_str!("../viewer/fonts/OFL.txt");

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Whole numbers as text: each one zigzagged (0, -1, 1, -2 … become 0, 1, 2, 3 …), then written 5 bits a digit, lowest
/// first, with the 6th bit set on every digit but the last. Small numbers take one digit.
pub fn pack(values: &[i64]) -> String {
    let mut s = String::with_capacity(values.len() * 2);
    for &v in values {
        let mut z = ((v << 1) ^ (v >> 63)) as u64;
        while z >= 32 {
            s.push(DIGITS[(32 | (z & 31)) as usize] as char);
            z >>= 5;
        }
        s.push(DIGITS[z as usize] as char);
    }
    s
}

/// The inverse of `pack` (the page's `unpack` does the same).
pub fn unpack(s: &str) -> Vec<i64> {
    let mut out = vec![];
    let (mut z, mut shift) = (0u64, 0);
    for c in s.bytes() {
        let d = DIGITS.iter().position(|&x| x == c).unwrap_or(0) as u64;
        z |= (d & 31) << shift;
        if d & 32 != 0 {
            shift += 5;
        } else {
            out.push(((z >> 1) as i64) ^ -((z & 1) as i64));
            z = 0;
            shift = 0;
        }
    }
    out
}

/// Steps between values (the first is kept as it is).
fn steps(v: &[i64]) -> Vec<i64> {
    let mut prev = 0;
    v.iter()
        .map(|&x| {
            let d = x - prev;
            prev = x;
            d
        })
        .collect()
}

/// Steps between headings in tenths of a degree, the short way round (-1800..1799).
fn turn_steps(v: &[i64]) -> Vec<i64> {
    let mut prev = 0;
    v.iter()
        .map(|&x| {
            let d = (x - prev + 1800).rem_euclid(3600) - 1800;
            prev = x;
            d
        })
        .collect()
}

pub fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len() * 4 / 3 + 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// What the pages say of a stopped match (result.json `stopped`, written when a signal to the runner stopped it), in
/// plain words: the time, the signal, the phase and each side's lane then. None for a match that was not stopped.
/// `names` are the sides' names, A first.
pub fn stopped_words(stopped: &Value, names: [&str; 2]) -> Option<String> {
    let sig = stopped["signal"].as_str()?;
    let phase = stopped["phase"].as_str().unwrap_or("");
    let phase = match phase.split_once('-') {
        _ if phase == "build" => "the build".to_string(),
        Some(("break", k)) => format!("break {k}"),
        Some(("round", k)) => format!("round {k} (in its battles, or just after them)"),
        _ if phase.is_empty() => "an unknown phase".to_string(),
        _ => phase.to_string(),
    };
    let mut s = format!("Stopped at {} by {sig} to the runner, in {phase}.", stopped["at"].as_str().unwrap_or("an unknown time"));
    for (i, slot) in ["A", "B"].iter().enumerate() {
        let lane = match stopped["sides"][slot].as_str() {
            Some("cut") => "its lane was running and was cut",
            Some("finished") => "its lane had finished the phase",
            Some("paused") => "its lane was paused",
            Some("not started") => "its lane had not started",
            Some("not running") => "no lane of it was running",
            Some("house bot") => "a house bot, no lane",
            _ => continue,
        };
        s += &format!(" {}: {lane}.", names[i]);
    }
    s += " Every lane was cut and has exited; the match is void and not counted.";
    Some(s)
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A model id as the viewer names models: `claude-opus-5-5` → "Opus 5.5"; anything else as it is.
pub fn model_name(id: &str) -> String {
    let Some(rest) = id.strip_prefix("claude-") else { return id.to_string() };
    let mut parts = rest.split('-');
    let family = parts.next().unwrap_or("");
    let version: Vec<&str> = parts.collect();
    let mut name: String = family.chars().take(1).flat_map(char::to_uppercase).chain(family.chars().skip(1)).collect();
    if !version.is_empty() {
        name.push(' ');
        name.push_str(&version.join("."));
    }
    name
}

/// A side's spec (`result.json` → sides.X.spec) as words: the name, the effort, and how it ran.
pub fn side_names(spec: &Value) -> (String, Option<String>, String) {
    let s = |k: &str| spec.get(k).and_then(Value::as_str).unwrap_or("");
    if s("kind") == "house" {
        return (s("bot").to_string(), None, "house bot".into());
    }
    let effort = spec.get("effort").and_then(Value::as_str).map(String::from);
    // the harness under the name (neutral-harness design 7.2); an old folder's is worked out from its lane
    let h = Harness::of_spec(spec).expect("a model side has a harness");
    let (name, how) = if h.name == "standin" {
        // the plan's name, once: plan "stand-in" is "stand-in", plan "ok" is "stand-in ok"
        let m = s("model");
        (if m == "stand-in" || m.starts_with("stand-in ") { m.to_string() } else { format!("stand-in {m}") }, "stand-in lane (no model)".to_string())
    } else {
        (model_name(s("model")), h.label())
    };
    (name, effort, how)
}

pub use crate::season::cell_key;

/// Lines added and removed from `old` to `new` (the count `diag` makes for the report).
pub fn lines_changed(old: &str, new: &str) -> (usize, usize) {
    crate::diag::lines_diff(old, new)
}

fn num(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// The most the page reads of one file of a match folder (a replay record of a long battle is several MB).
const READ_MAX: u64 = 256 << 20;

/// The text of `dir/rel`, through the host-file rule (src/hostfile.rs): never a link, a FIFO or a path out of `dir`.
fn text_in(dir: &Path, rel: &str) -> Result<String, String> {
    read_host_text(dir, rel, READ_MAX)
}

fn json_in(dir: &Path, rel: &str) -> Result<Value, String> {
    let t = text_in(dir, rel)?;
    serde_json::from_str(&t).map_err(|e| format!("{}: {e}", dir.join(rel).display()))
}

/// The first `limit` characters of a text file of the match folder, trimmed; None when it is missing, empty or refused.
fn read_text(dir: &Path, rel: &str, limit: usize) -> Option<String> {
    // four bytes cover a character, and a cut inside one only changes its last character
    let t = read_host_text(dir, rel, limit as u64 * 4 + 4).ok()?;
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    Some(if t.chars().count() > limit { format!("{}…", t.chars().take(limit).collect::<String>()) } else { t.to_string() })
}

/// One round's record, packed for the page. `west` is the index (0 = A, 1 = B) of the side that started west.
/// The record folders of round k, relative to the match folder: `rounds/k/1`, `rounds/k/2`, ... for a round of
/// several battles (its summary.json is a bb1-round/1), or `rounds/k` itself for a match made when a round was one
/// battle. A round of several battles whose summary lists none is an error that names the record.
pub fn battle_dirs(dir: &Path, k: i64) -> Result<Vec<String>, String> {
    match json_in(dir, &format!("rounds/{k}/summary.json")) {
        Ok(r) if r["format"] == "bb1-round/1" => match r["battles"].as_array().map_or(0, Vec::len) {
            0 => Err(format!("{}: a bb1-round/1 summary with no battles", dir.join(format!("rounds/{k}/summary.json")).display())),
            n => Ok((1..=n).map(|b| format!("rounds/{k}/{b}")).collect()),
        },
        _ => Ok(vec![format!("rounds/{k}")]),
    }
}

fn round_data(dir: &Path, rel: &str, west: usize) -> Result<Value, String> {
    let r = json_in(dir, &format!("{rel}/replay.json"))?;
    let map = r.get("map").ok_or("replay.json: map missing")?;
    let rows = r.get("ticks").and_then(Value::as_array).ok_or("replay.json: ticks missing")?;
    // ticks rows: [tick, then x, y, hull, speed, turret, armour, reload for west and for east, then sees].
    let mut tanks = vec![];
    for t in 0..2 {
        let col = |i: usize, f: fn(&Value, &str) -> Result<i64, String>| -> Result<Vec<i64>, String> {
            rows.iter().map(|row| f(&row[1 + 7 * t + i], "ticks")).collect()
        };
        let x = col(0, milli)?;
        let y = col(1, milli)?;
        let hull = col(2, crate::load::deci)?;
        let turret = col(4, crate::load::deci)?;
        let armour = col(5, |v, w| v.as_i64().ok_or(format!("{w}: armour")))?;
        tanks.push(json!({
            "x": pack(&steps(&x)), "y": pack(&steps(&y)), "h": pack(&turn_steps(&hull)),
            "tu": pack(&turn_steps(&turret)), "a": pack(&steps(&armour)),
        }));
    }
    // Sight: the ticks where it changes (unseen at the start).
    let mut sight = vec![];
    let mut seen = false;
    for row in rows {
        let s = row[15].as_i64() == Some(1);
        if s != seen {
            sight.push(row[0].as_i64().unwrap_or(0));
            seen = s;
        }
    }
    let side = |v: Option<&Value>| -> i64 {
        match v.and_then(Value::as_str) {
            Some("west") => 0,
            Some("east") => 1,
            _ => -1,
        }
    };
    let mut shells = vec![];
    for s in r.get("shells").and_then(Value::as_array).into_iter().flatten() {
        let ended = s.get("ended").and_then(Value::as_i64).unwrap_or(-1);
        let end = |k: &str| if ended >= 0 { milli(&s[k], k).unwrap_or(0) } else { 0 };
        shells.push(json!([
            side(s.get("owner")),
            num(s, "fired"),
            milli(&s["x"], "x")?,
            milli(&s["y"], "y")?,
            crate::load::deci(&s["heading"], "heading")?,
            ended,
            end("end_x"),
            end("end_y"),
            if s.get("hit").is_some_and(|h| !h.is_null()) { 1 } else { 0 },
            num(s, "damage"),
        ]));
    }
    // Events for the list: everything but shots and bursts (the track shows those). A run of zone damage on
    // consecutive ticks becomes one event: [tick, "zone", tank, damage, last tick, armour after].
    let mut events: Vec<Value> = vec![];
    let mut zone_run: [Option<usize>; 2] = [None, None];
    let mut bumps = [0u32; 2];
    for e in r.get("events").and_then(Value::as_array).into_iter().flatten() {
        let tick = num(e, "tick");
        let tank = side(e.get("tank"));
        let ty = e.get("type").and_then(Value::as_str).unwrap_or("");
        match ty {
            "fired" | "burst" => {}
            "bump" => {
                if tank >= 0 {
                    bumps[tank as usize] += 1;
                }
            }
            "zone" => {
                let t = tank.max(0) as usize;
                let dmg = num(e, "damage");
                let armour = num(e, "armour");
                if let Some(i) = zone_run[t] {
                    let ev = events[i].as_array_mut().unwrap();
                    if ev[4].as_i64() == Some(tick - 1) {
                        ev[3] = json!(ev[3].as_i64().unwrap_or(0) + dmg);
                        ev[4] = json!(tick);
                        ev[5] = json!(armour);
                        continue;
                    }
                }
                zone_run[t] = Some(events.len());
                events.push(json!([tick, "zone", tank, dmg, tick, armour]));
            }
            "hit" => events.push(json!([tick, "hit", tank, num(e, "damage"), num(e, "armour"), side(e.get("by"))])),
            "sight-gained" | "sight-lost" => events.push(json!([tick, ty, -1])),
            "destroyed" => events.push(json!([tick, "destroyed", tank])),
            "end" => events.push(json!([tick, "end", side(e.get("winner")), e.get("how").cloned().unwrap_or(Value::Null), num(e, "margin")])),
            "error" | "warning" => {
                let msg: String = e.get("message").and_then(Value::as_str).unwrap_or("").lines().next().unwrap_or("").chars().take(160).collect();
                events.push(json!([tick, ty, tank, msg]));
            }
            _ => {}
        }
    }
    // Marks: per tank, the ticks (as steps), positions (steps) and texts (an index into `texts`).
    let mut texts: Vec<String> = vec![];
    let mut marks = vec![(vec![], vec![], vec![], vec![]), (vec![], vec![], vec![], vec![])];
    for m in r.get("marks").and_then(Value::as_array).into_iter().flatten() {
        let t = side(m.get(1));
        if t < 0 {
            continue;
        }
        let text = m[4].as_str().unwrap_or("").to_string();
        let i = match texts.iter().position(|x| *x == text) {
            Some(i) => i,
            None => {
                texts.push(text);
                texts.len() - 1
            }
        };
        let mk = &mut marks[t as usize];
        mk.0.push(m[0].as_i64().unwrap_or(0));
        // A mark far outside the arena is drawn at its edge.
        mk.1.push(milli(&m[2], "mark")?.clamp(-2000, 42000));
        mk.2.push(milli(&m[3], "mark")?.clamp(-2000, 26000));
        mk.3.push(i as i64);
    }
    let marks: Vec<Value> = marks
        .iter()
        .map(|(t, x, y, s)| json!({"t": pack(&steps(t)), "x": pack(&steps(x)), "y": pack(&steps(y)), "s": pack(s)}))
        .collect();
    let summary = r.get("summary").cloned().unwrap_or(Value::Null);
    let res = summary.get("result").cloned().unwrap_or(Value::Null);
    let st = |t: &str| {
        let s = &summary["tanks"][t];
        json!({"shots": num(s, "shots"), "hits": num(s, "hits"), "zone": num(s, "zone_damage"), "errors": num(s, "errors"),
               "ops_max": num(s, "ops_max"), "ops_median": num(s, "ops_median")})
    };
    let winner = match res.get("winner").and_then(Value::as_str) {
        Some("west") => json!(west),
        Some("east") => json!(1 - west),
        _ => Value::Null,
    };
    let start = |k: &str| -> Result<Value, String> {
        let a = &map["starts"][k];
        Ok(json!([milli(&a[0], "start")?, milli(&a[1], "start")?]))
    };
    let rules = map.get("rules").cloned().unwrap_or(Value::Null);
    let zf: Vec<i64> = rules["zone_final"].as_array().map(|a| a.iter().map(|v| milli(v, "zone").unwrap_or(0)).collect()).unwrap_or_default();
    Ok(json!({
        "n": rows.len(),
        "west": west,
        "winner": winner,
        "how": res.get("how").cloned().unwrap_or(Value::Null),
        "ticks": num(&res, "ticks"),
        "margin": num(&res, "margin"),
        "rows": map["rows"],
        "starts": [start("west")?, start("east")?],
        "rules": {
            "w": num(&rules, "width"), "h": num(&rules, "height"), "max": num(&rules, "max_ticks"),
            "zs": num(&rules, "zone_start"), "ze": num(&rules, "zone_end"), "zf": zf,
            "armour": num(&rules, "armour"),
            "radius": milli(&rules["tank_radius"], "radius").unwrap_or(450),
            "muzzle": milli(&rules["muzzle"], "muzzle").unwrap_or(600),
            "shell": milli(&rules["shell_speed"], "shell").unwrap_or(400),
        },
        "tanks": tanks,
        "sight": sight,
        "in_sight": num(&summary, "in_sight_ticks"),
        "shells": shells,
        "events": events,
        "bumps": bumps,
        "marks": marks,
        "texts": texts,
        "stats": [st("west"), st("east")],
    }))
}

/// The whole match, for the page.
pub fn match_data(dir: &Path) -> Result<Value, String> {
    let m = json_in(dir, "match.json")?;
    // A match still being played has no result.json yet: its page is made from what the runner has recorded so far.
    let (res, live) = match json_in(dir, "result.json") {
        Ok(res) => (res, None),
        Err(e) => live_result(dir, &m).ok_or(e).map(|(res, live)| (res, Some(live)))?,
    };
    let mut sides = vec![];
    let mut names = vec![];
    for slot in ["A", "B"] {
        let s = &res["sides"][slot];
        let spec = crate::harness::side_spec(s, &m["sides"][slot]);
        let (name, effort, how) = side_names(&spec);
        let lane = spec.get("lane").and_then(Value::as_str).unwrap_or("");
        names.push(name.clone());
        sides.push(json!({
            "slot": slot, "name": name, "effort": effort, "how": how, "cell": cell_key(&spec), "harness": Harness::of_spec(&spec).map(|h| h.json()).unwrap_or(Value::Null), "lane": lane,
            "house": spec.get("kind").and_then(Value::as_str) == Some("house"),
            "plan": lane.starts_with("plan/"),
            "label": s.get("label").cloned().unwrap_or(Value::Null),
            "usd": s.get("usd").and_then(Value::as_f64).unwrap_or(0.0),
            "time_s": s.get("time_s").and_then(Value::as_f64).unwrap_or(0.0),
            "flags": s.get("flags").cloned().unwrap_or(json!([])),
        }));
    }
    // Two sides with one name (a model against itself) get their slot letters.
    if names[0] == names[1] {
        for (i, s) in sides.iter_mut().enumerate() {
            s["name"] = json!(format!("{} ({})", names[i], ["A", "B"][i]));
        }
    }
    let mut rounds = vec![];
    let mut played = 0;
    for r in res.get("rounds").and_then(Value::as_array).into_iter().flatten() {
        let k = num(r, "round");
        let west = if r.get("west").and_then(Value::as_str) == Some("B") { 1 } else { 0 };
        let round_winner = match r.get("winner").and_then(Value::as_str) {
            Some("A") => json!(0),
            Some("B") => json!(1),
            _ => Value::Null,
        };
        // What each side changed in the break before this round (its build, for round 1).
        let mut changes = vec![];
        for slot in ["A", "B"] {
            let s = &res["sides"][slot];
            if s.get("label").and_then(Value::as_str) == Some("house") {
                changes.push(Value::Null);
                continue;
            }
            let script_of = |round: i64| -> Option<(String, String)> {
                let e = s["scripts"].as_array()?.iter().find(|e| num(e, "round") == round)?;
                let rel = e["script"].as_str()?;
                Some((e["sha256"].as_str().unwrap_or("").to_string(), text_in(dir, rel).unwrap_or_default()))
            };
            let phase = if k == 1 { "build".to_string() } else { format!("break-{}", k - 1) };
            let flags: Vec<String> = s["flags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|f| f.strip_prefix(&format!("{phase}: ")).map(String::from))
                .collect();
            let mut c = JMap::new();
            c.insert("phase".into(), json!(phase));
            c.insert("flags".into(), json!(flags));
            match (script_of(k), if k > 1 { script_of(k - 1) } else { None }) {
                (Some((sha, now)), Some((old_sha, old))) => {
                    let (plus, minus) = lines_changed(&old, &now);
                    c.insert("plus".into(), json!(plus));
                    c.insert("minus".into(), json!(minus));
                    c.insert("same".into(), json!(sha == old_sha));
                }
                (Some((_, now)), None) => {
                    c.insert("lines".into(), json!(now.lines().count()));
                }
                _ => {}
            }
            if k > 1 {
                let note = read_text(dir, &format!("sides/{slot}/work/notes/round-{}.md", k - 1), 600);
                c.insert("note".into(), json!(note));
            }
            changes.push(Value::Object(c));
        }
        // One entry a battle: `b` of `nb`, and the round's winner `rw` (counted in the score at the round's last battle)
        // and points `rp`, in halves [A, B] (a battle won 2, a draw 1 each), when the round has them.
        let dirs = battle_dirs(dir, k)?;
        let nb = dirs.len();
        let rp = match (points_halves(&r["points"]["A"]), points_halves(&r["points"]["B"])) {
            (Some(a), Some(b)) => json!([a, b]),
            _ => Value::Null,
        };
        for (b, rel) in dirs.iter().enumerate() {
            let mut rd = round_data(dir, rel, west)?;
            rd["k"] = json!(k);
            rd["b"] = json!(b + 1);
            rd["nb"] = json!(nb);
            rd["rw"] = round_winner.clone();
            if !rp.is_null() {
                rd["rp"] = rp.clone();
            }
            rd["changes"] = json!(changes);
            rounds.push(rd);
        }
        played += 1;
    }
    let score = |s: &str| res["score"].get(s).and_then(Value::as_i64).unwrap_or(0);
    let winner = match res.get("winner").and_then(Value::as_str) {
        Some("A") => json!(0),
        Some("B") => json!(1),
        _ => Value::Null,
    };
    let mut d = json!({
        "format": "bb1-view/1",
        "id": res.get("id").or(m.get("id")).cloned().unwrap_or(Value::Null),
        "created": m.get("created").cloned().unwrap_or(Value::Null),
        "ended": res.get("ended").cloned().unwrap_or(Value::Null),
        "deal": m["deal"].get("name").cloned().unwrap_or(Value::Null),
        "test": m["deal"].get("test").and_then(Value::as_bool).unwrap_or(false),
        "environment": res.get("environment").filter(|e| !e.is_null()).or(m.get("environment")).and_then(|e| e["words"].as_str()).map_or(Value::Null, |w| json!(w)),
        "of": m["deal"].get("rounds").and_then(Value::as_i64).unwrap_or(5),
        "label": res.get("label").cloned().unwrap_or(Value::Null),
        "error": res.get("error").cloned().unwrap_or(Value::Null),
        "score": [score("A"), score("B")],
        "winner": winner,
        "sides": sides,
        "rounds": rounds,
    });
    // only a stopped match has it, so the page of any other match is as it was
    if let Some(st) = res.get("stopped").filter(|v| v.is_object()) {
        d["stopped"] = st.clone();
    }
    if let Some(mut live) = live {
        live["played"] = json!(played);
        live["of"] = d["of"].clone();
        d["live"] = live;
    }
    Ok(d)
}

/// The runner's records of a match that has no result.json yet, in the shape of a result.json, and what the page says
/// of the match's state. A round is finished when the runner's log has its line (the runner writes it after the round's
/// record is complete); a hold or a pause is open from its log line until the line that ends it. None when the folder
/// has no log: it is not a match being played.
fn live_result(dir: &Path, m: &Value) -> Option<(Value, Value)> {
    let log = text_in(dir, "runner.log").ok()?;
    let mut played: Vec<(i64, usize)> = vec![];
    let (mut held, mut paused): (Option<(String, String)>, Option<(String, String)>) = (None, None);
    let mut last = "";
    for line in log.lines() {
        let Some((at, msg)) = line.split_once(' ') else { continue };
        last = at;
        let at = at.to_string();
        if let Some(rest) = msg.strip_prefix("round ") {
            // "round 2: side A won (west B, map 2)"
            let k = rest.split(':').next().and_then(|k| k.parse::<i64>().ok());
            let west = rest.split("(west ").nth(1).map(|w| w.starts_with('B') as usize);
            if let (Some(k), Some(west)) = (k, west) {
                played.push((k, west));
            }
        } else if let Some(rest) = msg.strip_prefix("hold (") {
            let why = rest.split("): the match waits").next().unwrap_or(rest);
            held = Some((at, why.to_string()));
        } else if let Some(rest) = msg.strip_prefix("held: ") {
            // the hook's own words for why the match still waits
            if let Some(h) = &mut held {
                h.1 = rest.rsplit_once(" (asking again").map_or(rest, |r| r.0).to_string();
            }
        } else if msg.starts_with("hold over after") {
            held = None;
        } else if let Some(rest) = msg.strip_prefix("side ").and_then(|r| r.split_once(": pause (")) {
            let why = rest.1.strip_suffix(')').unwrap_or(rest.1);
            if !why.starts_with("hold:") && !why.starts_with("the other side's pause") {
                paused = Some((at, why.to_string()));
            }
        } else if msg.starts_with("side ") && msg.contains(": resumed after a pause") {
            paused = None;
        }
    }
    // only the rounds whose record is on disk, in order
    let mut rounds = vec![];
    let mut score = [0i64; 2];
    for (k, west) in played {
        let Ok(summary) = json_in(dir, &format!("rounds/{k}/summary.json")) else { break };
        let slot = |i: usize| ["A", "B"][i];
        let winner = match summary["result"]["winner"].as_str() {
            Some("west") => Some(west),
            Some("east") => Some(1 - west),
            _ => None,
        };
        if let Some(w) = winner {
            score[w] += 1;
        }
        let mut r = json!({"round": k, "west": slot(west), "winner": winner.map(slot)});
        // a round of several battles has its points (in halves) by west and east
        if let (Some(w), Some(e)) = (summary["result"]["points_halves"]["west"].as_u64(), summary["result"]["points_halves"]["east"].as_u64()) {
            let (a, b) = if west == 0 { (w, e) } else { (e, w) };
            r["points"] = json!({"A": crate::runner::halves(a as u32), "B": crate::runner::halves(b as u32)});
        }
        rounds.push(r);
    }
    let mut sides = JMap::new();
    for slot in ["A", "B"] {
        let spec = m["sides"].get(slot).cloned().unwrap_or(Value::Null);
        let house = spec.get("kind").and_then(Value::as_str) == Some("house");
        // a finished turn leaves its row in phases/<phase>/phase.json, a retry in phases/<phase>-retry/phase.json
        let mut phases: Vec<(i64, bool, Value)> = vec![];
        let phases_rel = format!("sides/{slot}/phases");
        for e in host_dir(dir, &phases_rel).and_then(|d| std::fs::read_dir(d).map_err(|e| e.to_string())).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let (base, retry) = name.strip_suffix("-retry").map_or((name.as_str(), false), |b| (b, true));
            let no = if base == "build" { 0 } else { base.strip_prefix("break-").and_then(|n| n.parse().ok()).unwrap_or(-1) };
            if let (true, Ok(row)) = (no >= 0, json_in(dir, &format!("{phases_rel}/{name}/phase.json"))) {
                phases.push((no, retry, row));
            }
        }
        phases.sort_by_key(|p| (p.0, p.1));
        let (mut usd, mut secs, mut flags) = (0.0, 0.0, vec![]);
        for (j, (no, retry, p)) in phases.iter().enumerate() {
            let name = p["phase"].as_str().unwrap_or("");
            secs += p["time_s"].as_f64().unwrap_or(0.0);
            flags.extend(p["limits_hit"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|l| format!("{name}: {l}")));
            // a retry shares its phase's ledger: the phase's last row has its money and its check
            if phases.get(j + 1).is_some_and(|q| q.0 == *no) {
                continue;
            }
            usd += p["ledger"]["usd"].as_f64().unwrap_or(0.0);
            if name != "build" && p["check"]["ok"] == false {
                let why = if *retry { "the hand-in failed the check twice".to_string() } else { p["ended"].as_str().unwrap_or("").to_string() };
                flags.push(format!("{name}: kept the previous script ({why})"));
            }
        }
        // the script a round played is the one in its record
        let scripts: Vec<Value> = rounds
            .iter()
            .filter_map(|r| {
                let k = r["round"].as_i64()?;
                let side = if r["west"] == slot { "west" } else { "east" };
                let first = battle_dirs(dir, k).ok()?.into_iter().next()?;
                let rel = format!("{first}/scripts/{side}.js");
                let sha = open_host_file(dir, &rel).ok().and_then(|mut f| {
                    let mut b = vec![];
                    std::io::Read::read_to_end(&mut f, &mut b).ok()?;
                    Some(Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect::<String>())
                })?;
                Some(json!({"round": k, "script": rel, "sha256": sha}))
            })
            .collect();
        sides.insert(slot.into(), json!({
            "spec": spec, "label": if house { json!("house") } else { Value::Null },
            "usd": (usd * 1e4_f64).round() / 1e4, "time_s": (secs * 10.0_f64).round() / 10.0, "flags": flags, "scripts": scripts,
        }));
    }
    let res = json!({"id": m["id"], "sides": sides, "rounds": rounds, "score": {"A": score[0], "B": score[1]}});
    let state = |s: Option<(String, String)>| s.map(|(since, why)| json!({"since": since, "why": why}));
    let live = json!({"paused": state(held.or(paused)), "last": last});
    Some((res, live))
}

pub fn fonts_css() -> String {
    format!(
        "@font-face{{font-family:Geist;font-weight:100 900;font-display:block;src:url(data:font/woff2;base64,{})format('woff2')}}\n\
         @font-face{{font-family:'Geist Mono';font-weight:100 900;font-display:block;src:url(data:font/woff2;base64,{})format('woff2')}}\n",
        base64(GEIST),
        base64(GEIST_MONO)
    )
}

/// A round's points for one side in halves, from result.json's text ("1.5") or a number (1.5).
pub fn points_halves(v: &Value) -> Option<u64> {
    let x = v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok())?;
    let h = (x * 2.0).round();
    (h >= 0.0 && (x * 2.0 - h).abs() < 1e-9).then_some(h as u64)
}

/// Points in halves as the pages write them: 3 -> "1½", 1 -> "½", 4 -> "2".
pub fn points_text(h: u64) -> String {
    match (h / 2, h % 2) {
        (0, 1) => "½".into(),
        (n, 1) => format!("{n}½"),
        (n, _) => format!("{n}"),
    }
}

/// A round's best-of-three score as the pages write it, side A first: "2–1", "1½–1½".
pub fn round_score_text(a: u64, b: u64) -> String {
    format!("{}–{}", points_text(a), points_text(b))
}

/// The page's text for readers without scripts: the score and the rounds.
fn plain_summary(d: &Value, sheet: Option<&str>) -> String {
    let name = |i: usize| html_escape(d["sides"][i]["name"].as_str().unwrap_or(""));
    let mut s = format!(
        "<p><b>{}</b> {} : {} <b>{}</b> · {}</p>",
        name(0),
        d["score"][0],
        d["score"][1],
        name(1),
        html_escape(d["label"].as_str().unwrap_or(""))
    );
    if let Some(w) = stopped_words(&d["stopped"], [0, 1].map(|i| d["sides"][i]["name"].as_str().unwrap_or(""))) {
        s.push_str(&format!("<p><b>Stopped.</b> {}</p>", html_escape(w.trim_start_matches("Stopped "))));
    }
    // the harness of each model side (neutral-harness design 7.2)
    let hs: Vec<String> = (0..2).filter(|&i| !d["sides"][i]["harness"].is_null()).map(|i| format!("{} {}", name(i), html_escape(d["sides"][i]["how"].as_str().unwrap_or("")))).collect();
    if !hs.is_empty() {
        s.push_str(&format!("<p>Harness: {}</p>", hs.join(" · ")));
    }
    s.push_str("<ul>");
    let rounds: Vec<&Value> = d["rounds"].as_array().into_iter().flatten().collect();
    for (j, r) in rounds.iter().enumerate() {
        let who = match r["winner"].as_u64() {
            Some(i) => format!("{} won", name(i as usize)),
            None => "a draw".into(),
        };
        let what = if r["nb"].as_u64().unwrap_or(1) > 1 { format!("Round {}, battle {}", r["k"], r["b"]) } else { format!("Round {}", r["k"]) };
        s.push_str(&format!("<li>{what}: {who} ({}, {} ticks)</li>", html_escape(r["how"].as_str().unwrap_or("")), r["ticks"]));
        // after a round's last battle, the round on points
        let last = rounds.get(j + 1).is_none_or(|n| n["k"] != r["k"]);
        if let (true, Some(a), Some(b)) = (last, r["rp"][0].as_u64(), r["rp"][1].as_u64()) {
            let rwho = match r["rw"].as_u64() {
                Some(i) => format!("{} won it", name(i as usize)),
                None => "a draw".into(),
            };
            s.push_str(&format!("<li><b>Round {}: {rwho}, {} on battle points</b></li>", r["k"], round_score_text(a, b)));
        }
    }
    s.push_str("</ul>");
    if d.get("live").is_some() {
        s.push_str(&format!("<p>{}</p>", html_escape(&live_line(&d["live"]))));
    }
    if let Some(f) = sheet {
        s.push_str(&format!("<p><a href=\"{}\">Stat sheet</a></p>", html_escape(f)));
    }
    s.push_str("<p>The replay needs JavaScript.</p>");
    s
}

/// What a page of a match in progress says first: how many rounds are played, and a hold or pause with its reason.
fn live_line(l: &Value) -> String {
    let played = l["played"].as_u64().unwrap_or(0);
    let mut s = if played == 0 { format!("In progress: no round of {} played yet", l["of"]) } else { format!("In progress: round {played} of {} played", l["of"]) };
    if let Some(p) = l["paused"].as_object() {
        s += &format!(" · paused since {}: {}", p["since"].as_str().unwrap_or(""), p["why"].as_str().unwrap_or(""));
    }
    s
}

/// The page for one match folder.
pub fn match_page(dir: &Path) -> Result<(String, Value), String> {
    match_page_with(dir, None)
}

/// The page for one match folder, with a link to its stat sheet (the file name, beside the page) when there is one.
pub fn match_page_with(dir: &Path, sheet: Option<&str>) -> Result<(String, Value), String> {
    let d = match_data(dir)?;
    let title = format!(
        "{} vs {} · Battle Bench",
        d["sides"][0]["name"].as_str().unwrap_or("A"),
        d["sides"][1]["name"].as_str().unwrap_or("B")
    );
    // JSON inside <script>: no "</" may end the element early.
    let data = serde_json::to_string(&d).map_err(|e| e.to_string())?.replace("</", "<\\/");
    let page = TEMPLATE
        .replace("{{CANARY}}", crate::record::CANARY)
        .replace("{{TITLE}}", &html_escape(&title))
        .replace("{{FONTS}}", &fonts_css())
        .replace("{{CSS}}", CSS)
        .replace("{{SHEET}}", &sheet.map_or(String::new(), |f| format!("<a class=\"pill sheetlink\" href=\"{}\">Stat sheet</a>", html_escape(f))))
        .replace("{{NOSCRIPT}}", &plain_summary(&d, sheet))
        .replace("{{DATA}}", &data)
        .replace("{{JS}}", JS);
    // A match in progress gets one more script, after the page's own; a finished match's page has none of it.
    // a stopped match says so above the replay, in the page's own card style (no change to viewer/*: other pages keep
    // their bytes)
    let page = match stopped_words(&d["stopped"], [0, 1].map(|i| d["sides"][i]["name"].as_str().unwrap_or(""))) {
        Some(w) => page.replacen(
            "<div class=\"main\" id=\"main\">",
            &format!("<style>#stopped{{margin:0 28px 20px;padding:14px 18px}}@media (max-width:820px){{#stopped{{margin:0 16px 14px}}}}</style><div class=\"card\" id=\"stopped\" role=\"status\"><div class=\"cap\">Stopped</div><p class=\"note\" style=\"margin-top:6px\">{}</p></div>\n  <div class=\"main\" id=\"main\">", html_escape(&w)),
            1,
        ),
        None => page,
    };
    let page = match (d.get("live"), page.rfind("</body>")) {
        (Some(_), Some(at)) => format!("{}<script>{LIVE_JS}</script>\n{}", &page[..at], &page[at..]),
        // a match that ended void after a round has no winner, and viewer.js calls that a draw: one more script says
        // what it was (a finished match's page, which has none of it, keeps its bytes)
        (None, Some(at)) if d["label"] == "void" && d["rounds"].as_array().is_some_and(|r| !r.is_empty()) => format!("{}<script>{VOID_JS}</script>\n{}", &page[..at], &page[at..]),
        _ => page,
    };
    Ok((page, d))
}

/// Where pages go: `--out`, else the settings' `views` (default `views/` in the repository).
pub fn out_dir(given: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return Ok(p);
    }
    let root = crate::boxes::root();
    let cfg = crate::boxes::Config::load(&root)?;
    Ok(cfg.path("/views").unwrap_or_else(|| root.join("views")))
}

/// The settings' `view_links`: a folder that gets a link to each page written (a web server's uploads, say).
pub fn links_dir() -> Option<PathBuf> {
    let root = crate::boxes::root();
    crate::boxes::Config::load(&root).ok()?.path("/view_links")
}

/// The links folder for pages written into `out`: only when `out` is the views folder itself (`out_dir(None)`). A page
/// written elsewhere (a scratch `--out`) is not linked, so it never re-points a link to the real page.
fn links_for(out: &Path) -> Option<PathBuf> {
    let links = links_dir()?;
    let same = |a: &Path| std::fs::canonicalize(a).or_else(|_| std::path::absolute(a));
    (same(out).ok()? == same(&out_dir(None).ok()?).ok()?).then_some(links)
}

/// Writes `name` into `out` (and OFL.txt beside it), and links it into the links folder when `out` is the views folder.
pub fn write_page(out: &Path, name: &str, page: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let file = out.join(name);
    std::fs::write(&file, page).map_err(|e| format!("{}: {e}", file.display()))?;
    std::fs::write(out.join("OFL.txt"), OFL).map_err(|e| format!("{}: {e}", out.display()))?;
    if let Some(links) = links_for(out) {
        std::fs::create_dir_all(&links).map_err(|e| format!("{}: {e}", links.display()))?;
        let abs = std::path::absolute(&file).map_err(|e| e.to_string())?;
        let link = links.join(name);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&abs, &link).map_err(|e| format!("{}: {e}", link.display()))?;
        let lic = links.join("OFL.txt");
        let _ = std::fs::remove_file(&lic);
        std::os::unix::fs::symlink(std::path::absolute(out.join("OFL.txt")).map_err(|e| e.to_string())?, &lic).map_err(|e| e.to_string())?;
    }
    Ok(file)
}

/// The file name of a match's page.
pub fn page_name(d: &Value, dir: &Path) -> String {
    let id = d["id"].as_str().map(String::from).unwrap_or_else(|| dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or("match".into()));
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    format!("{safe}.html")
}

const VIEW_USAGE: &str = "battlebench view MATCH_DIR... [--out DIR] [--open]
    Writes one replay page per match folder (design 6) to DIR (default: the settings' \"views\", else views/), with
    OFL.txt beside it, and links it into the settings' \"view_links\" folder when that is set and DIR is the
    \"views\" folder (a page written elsewhere by --out is not linked). --open opens the page (BB_OPEN, else
    xdg-open).";

/// `battlebench view MATCH_DIR... [--out DIR] [--open]`.
pub fn main(args: &[String]) -> Result<(), String> {
    let mut dirs = vec![];
    let (mut out, mut open) = (None, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                out = Some(PathBuf::from(args.get(i + 1).ok_or(VIEW_USAGE)?));
                i += 1;
            }
            "--open" => open = true,
            "-h" | "--help" => return Err(VIEW_USAGE.into()),
            a if a.starts_with("--") => return Err(format!("view: unknown option {a}\n{VIEW_USAGE}")),
            a => dirs.push(PathBuf::from(a)),
        }
        i += 1;
    }
    if dirs.is_empty() {
        return Err(VIEW_USAGE.into());
    }
    let out = out_dir(out)?;
    for dir in dirs {
        // a finished match gets its stat sheet beside the page, and the page links to it
        let sheet = if host_file(&dir, "result.json").is_ok() {
            match crate::sheet::write(&dir, &out) {
                Ok((html, _)) => html.file_name().map(|f| f.to_string_lossy().to_string()),
                Err(e) => {
                    eprintln!("view: no stat sheet for {}: {e}", dir.display());
                    None
                }
            }
        } else {
            None
        };
        let (page, d) = match_page_with(&dir, sheet.as_deref()).map_err(|e| format!("{}: {e}", dir.display()))?;
        let file = write_page(&out, &page_name(&d, &dir), &page)?;
        println!("{} ({} KB)", file.display(), page.len().div_ceil(1024));
        if open {
            let cmd = std::env::var("BB_OPEN").unwrap_or_else(|_| "xdg-open".into());
            std::process::Command::new(&cmd)
                .arg(&file)
                .stdin(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("--open: {cmd}: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trips() {
        let v = vec![0, -1, 1, 31, -32, 1000, -40000, 1 << 40, -(1 << 40), 3510, 0, 0];
        assert_eq!(unpack(&pack(&v)), v);
        assert_eq!(pack(&[0, -1, 1, 15]).len(), 4);
    }

    #[test]
    fn headings_turn_the_short_way() {
        assert_eq!(turn_steps(&[3590, 10, 3500]), vec![-10, 20, -110]);
    }

    #[test]
    fn names() {
        assert_eq!(model_name("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_name("claude-haiku-5-5"), "Haiku 5.5");
        assert_eq!(model_name("claude-opus-5-6"), "Opus 5.6");
        assert_eq!(model_name("claude-sonnet-5-6"), "Sonnet 5.6");
        assert_eq!(model_name("gpt-6.3-astra"), "gpt-6.3-astra");
    }

    #[test]
    fn lines() {
        assert_eq!(lines_changed("a\nb\nc\n", "a\nx\nc\nd\n"), (2, 1));
        assert_eq!(lines_changed("a\n", "a\n"), (0, 0));
        assert_eq!(lines_changed("", "a\nb"), (2, 0));
    }

    #[test]
    fn b64() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }
}
