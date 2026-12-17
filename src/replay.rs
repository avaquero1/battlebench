//! Playing a neutral record again from what it says about itself (bots, seed, round, map), and comparing every file:
//! the neutral record, both sides' views (`west/`, `east/`), the scripts beside it (`scripts/`, by their hash), and for a
//! round of several battles the round's own `summary.json` and `summary.md`. A file the run would not write, and a file
//! it would write that is missing, fail too. What is not checked is listed in the README ("What `replay` checks").

use std::path::Path;

use serde_json::Value;

use crate::engine::{Battle, SIDES};
use crate::load;
use crate::map::generate;
use crate::record::{files, Pov};
use crate::sandbox::{Limits, Script};

/// Each file of a battle's folder (path relative to it, `/` between parts) with whether it came out the same. A file
/// the new run wrote that is missing is named `<path> (missing)`; a file the run would not write is named
/// `<path> (not made by the runner)`; both count as different.
pub fn replay(dir: &Path) -> Result<Vec<(String, bool)>, String> {
    replay_battle(dir, false).map(|(files, _)| files)
}

/// One battle's folder. `in_round`: the battle is one of a match round (`rounds/k/b/`), whose side views the runner
/// always writes, with the map seed left out (design 3.3). Otherwise the side views are checked when the folder has
/// them, and the map seed is left out when their `map.json` leaves it out. Also returns the new neutral summary.json.
fn replay_battle(dir: &Path, in_round: bool) -> Result<(Vec<(String, bool)>, Value), String> {
    let summary = load::read_json(&dir.join("summary.json"))?;
    if summary.get("pov").and_then(|p| p.as_str()) != Some("neutral") {
        return Err("only a neutral record (with both bots) can be played again".into());
    }
    let bot = |k: &str| summary["bots"][k].as_str().map(String::from).ok_or(format!("summary: bots.{k} missing"));
    let (west, east) = (bot("west")?, bot("east")?);
    let seed = summary["seed"].as_u64().ok_or("summary: seed missing")?;
    let round = summary["round"].as_u64().unwrap_or(1) as u32;
    let score = [summary["score"]["west"].as_u64().unwrap_or(0) as u32, summary["score"]["east"].as_u64().unwrap_or(0) as u32];
    let (map, rules) = load::map(&load::read_json(&dir.join("map.json"))?)?;
    if let Some(ms) = map.seed {
        let fresh = generate(&rules, ms);
        if fresh.walls != map.walls || fresh.starts != map.starts {
            return Err(format!("map.json differs from the map its seed {ms} makes"));
        }
    }
    let mut scripts = vec![];
    let mut mk = |n: &str, side: &str| -> Result<Box<dyn crate::api::Controller>, String> {
        if let Some((_, hash)) = n.split_once(':') {
            // a script (`js:` or a house bot's name, then its hash): the copy beside the record, checked against the hash
            let name = format!("scripts/{side}.js");
            let p = dir.join(&name);
            let src = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            if Script::hash_name(&src)[3..] != *hash {
                return Err(format!("{} is not the script {n} that played", p.display()));
            }
            scripts.push(name);
            return Ok(Box::new(Script::new(n, &src, Limits::BB1)));
        }
        crate::bots::by_name(n).ok_or(format!("unknown bot {n:?}"))
    };
    let ctl = [mk(&west, "west")?, mk(&east, "east")?];
    let mut rec = Battle::new(&rules, &map, ctl, seed, round, score).run();
    rec.meta.rounds = summary["rounds"].as_u64().unwrap_or(0) as u32;
    rec.meta.battle = summary["battle"].as_u64().unwrap_or(0) as u32;
    rec.meta.battles = summary["battles"].as_u64().unwrap_or(0) as u32;
    let mut made = files(&rec, Pov::Neutral);
    let neutral: Value = serde_json::from_str(&made[1].1).map_err(|e| format!("the new summary.json: {e}"))?;
    // the sides' views, as `battle --sides [--secret-map]` writes them
    if in_round || SIDES.iter().any(|s| dir.join(s).is_dir()) {
        let secret = in_round
            || SIDES.iter().find_map(|s| load::read_json(&dir.join(s).join("map.json")).ok()).is_some_and(|m| m["seed"].is_null());
        let mut side_rec = rec.clone();
        if secret {
            side_rec.map.seed = None;
        }
        for (slot, s) in SIDES.iter().enumerate() {
            made.extend(files(&side_rec, Pov::Side(slot)).into_iter().map(|(n, b)| (format!("{s}/{n}"), b)));
        }
    }
    let (mut out, mut expected) = compare(dir, made);
    out.extend(scripts.iter().map(|s| (s.clone(), true)));
    expected.extend(scripts);
    out.extend(unexpected(dir, &expected));
    Ok((out, neutral))
}

/// A round of several battles (`rounds/k/` with `summary.json` of format `bb1-round/1` and `1/`, `2/`, ...): each
/// battle as `replay` checks it (`"battle b"`), then the round's own files (`"round"`): its summary.json and summary.md
/// made again from the new battles, and anything else in the folder.
pub fn replay_round(dir: &Path) -> Result<Vec<(String, Vec<(String, bool)>)>, String> {
    // the battles are the folders 1/, 2/, ... (not the round's summary.json, which is checked below)
    let n = (1..).take_while(|b| dir.join(b.to_string()).join("summary.json").is_file()).count();
    if n == 0 {
        return Err(format!("{}: no battle folders (1/, 2/, ...)", dir.display()));
    }
    let mut groups = vec![];
    let mut battles = vec![];
    for b in 1..=n {
        let (checked, summary) = replay_battle(&dir.join(b.to_string()), true).map_err(|e| format!("battle {b}: {e}"))?;
        groups.push((format!("battle {b}"), checked));
        battles.push(summary);
    }
    // the round's files, as the runner's `play_round` writes them
    let first = &battles[0];
    let k = first["round"].as_u64().unwrap_or(0) as u32;
    let rounds = first["rounds"].as_u64().unwrap_or(0) as u32;
    let score = [first["score"]["west"].as_u64().unwrap_or(0) as u32, first["score"]["east"].as_u64().unwrap_or(0) as u32];
    let round = crate::runner::round_summary(k, rounds, score, &battles);
    let made = vec![
        ("summary.json".to_string(), serde_json::to_string_pretty(&round).unwrap() + "\n"),
        ("summary.md".to_string(), crate::runner::round_md(&round, None)),
    ];
    let (mut checked, mut expected) = compare(dir, made);
    expected.extend((1..=n).map(|b| b.to_string()));
    checked.extend(unexpected(dir, &expected));
    groups.push(("round".to_string(), checked));
    Ok(groups)
}

/// Whether `dir` is a round of several battles: its summary.json has format `bb1-round/1`, or it has a battle folder
/// `1/` and no replay.json of its own (a round whose summary.json was changed or lost).
pub fn is_round(dir: &Path) -> bool {
    load::read_json(&dir.join("summary.json")).is_ok_and(|v| v["format"] == "bb1-round/1")
        || (dir.join("1").join("summary.json").is_file() && !dir.join("replay.json").exists())
}

/// Each made file against the one in `dir`, and the names compared.
fn compare(dir: &Path, made: Vec<(String, String)>) -> (Vec<(String, bool)>, Vec<String>) {
    let mut out = vec![];
    let mut names = vec![];
    for (name, body) in made {
        match std::fs::read(dir.join(&name)) {
            Ok(old) => out.push((name.clone(), old == body.as_bytes())),
            Err(_) => out.push((format!("{name} (missing)"), false)),
        }
        names.push(name);
    }
    (out, names)
}

/// Every file under `dir` that is not in `expected` (files, or folders checked on their own, relative to `dir`), and
/// every folder with nothing expected in it.
fn unexpected(dir: &Path, expected: &[String]) -> Vec<(String, bool)> {
    fn walk(root: &Path, d: &Path, expected: &[String], out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if expected.iter().any(|e| *e == rel) {
                continue;
            }
            if p.is_dir() && expected.iter().any(|e| e.starts_with(&format!("{rel}/"))) {
                walk(root, &p, expected, out);
            } else {
                out.push(if p.is_dir() { format!("{rel}/") } else { rel });
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, expected, &mut out);
    out.into_iter().map(|n| (format!("{n} (not made by the runner)"), false)).collect()
}
