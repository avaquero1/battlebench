//! Playing a neutral record again from what it says about itself (bots, seed, round, map), and comparing every file.

use std::path::Path;

use crate::engine::Battle;
use crate::load;
use crate::map::generate;
use crate::record::{files, Pov};
use crate::sandbox::{Limits, Script};

/// Each file of the record with whether the new run wrote the same bytes.
pub fn replay(dir: &Path) -> Result<Vec<(String, bool)>, String> {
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
    let mk = |n: &str, side: &str| -> Result<Box<dyn crate::api::Controller>, String> {
        if let Some((_, hash)) = n.split_once(':') {
            // a script (`js:` or a house bot's name, then its hash): the copy beside the record, checked against the hash
            let p = dir.join("scripts").join(format!("{side}.js"));
            let src = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            if Script::hash_name(&src)[3..] != *hash {
                return Err(format!("{} is not the script {n} that played", p.display()));
            }
            return Ok(Box::new(Script::new(n, &src, Limits::BB1)));
        }
        crate::bots::by_name(n).ok_or(format!("unknown bot {n:?}"))
    };
    let mut rec = Battle::new(&rules, &map, [mk(&west, "west")?, mk(&east, "east")?], seed, round, score).run();
    rec.meta.rounds = summary["rounds"].as_u64().unwrap_or(0) as u32;
    rec.meta.battle = summary["battle"].as_u64().unwrap_or(0) as u32;
    rec.meta.battles = summary["battles"].as_u64().unwrap_or(0) as u32;
    let mut out = vec![];
    for (name, body) in files(&rec, Pov::Neutral) {
        let old = std::fs::read(dir.join(&name)).unwrap_or_default();
        out.push((name, old == body.as_bytes()));
    }
    Ok(out)
}
