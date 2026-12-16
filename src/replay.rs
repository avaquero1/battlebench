//! Playing a neutral record again from what it says about itself (bots, seed, round, map), and comparing every file.

use std::path::Path;

use crate::engine::Battle;
use crate::load;
use crate::map::generate;
use crate::record::{files, Pov};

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
    let mk = |n: &str| crate::bots::by_name(n).ok_or(format!("unknown bot {n:?}"));
    let rec = Battle::new(&rules, &map, [mk(&west)?, mk(&east)?], seed, round, score).run();
    let mut out = vec![];
    for (name, body) in files(&rec, Pov::Neutral) {
        let old = std::fs::read(dir.join(&name)).unwrap_or_default();
        out.push((name, old == body.as_bytes()));
    }
    Ok(out)
}
