//! Playing a neutral record again from what it says about itself (bots, seed, round, map), and comparing every file:
//! the neutral record, both sides' views (`west/`, `east/`), the scripts beside it (`scripts/`, by their hash), and for a
//! round of several battles the round's own `summary.json` and `summary.md`. A file the run would not write, and a file
//! it would write that is missing, fail too. Not checked: the match folder's other files (times, costs, `runner.log`, the
//! sheet), and a side's own copies under `sides/<side>/work/`, which the model may change.
//!
//! A whole match folder (it has `match.json`) is checked as a match: every round as above, and then that the rounds
//! are the match's. Each battle's seed is the one the match seed gives, its map is the match's map of that round, its
//! numbers (round, battle, score before the round) are where it sits, its scripts are the ones result.json says played,
//! and result.json's rounds, score and winner are what the battles make. Every read goes through the host-file rule
//! (src/hostfile.rs): a link, a FIFO or a path out of the folder is never followed.

use std::fs::FileType;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

use serde_json::{json, Value};

use crate::engine::{Battle, SIDES};
use crate::hostfile::{host_dir, host_file, is_refusal, read_host_bytes, read_host_json, READ_MAX};
use crate::load;
use crate::map::generate;
use crate::record::{files, Pov};
use crate::runner::{self, SIDE_NAMES};
use crate::sandbox::{Limits, Script};

/// What a group of checks is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// One battle's files.
    Battle,
    /// A round's own files (its summary.json and summary.md).
    Round,
    /// The facts that tie the rounds to the match (`match.json` and `result.json`).
    Match,
}

/// One group of checks: its name (`round 2 battle 1`, `round 2`, `match`; empty for a lone battle), its folder
/// relative to the folder replayed, and each check with whether it held. A file check is named by the file; a failed
/// one says how (`(missing)`, `(not made by the runner)`, `(refused: ...)`). `notes`: what the reader should know
/// that is not a failure (the match was played by another engine build, and its files still came out the same).
#[derive(Debug)]
pub struct Group {
    pub what: String,
    pub rel: String,
    pub kind: Kind,
    pub checks: Vec<(String, bool)>,
    pub notes: Vec<String>,
}

/// Each file of a battle's folder (path relative to it, `/` between parts) with whether it came out the same. A file
/// the new run wrote that is missing is named `<path> (missing)`; a file the run would not write is named
/// `<path> (not made by the runner)`; both count as different.
pub fn replay(dir: &Path) -> Result<Vec<(String, bool)>, String> {
    replay_battle(dir, "", false).map(|p| p.checks)
}

/// Whatever `dir` is: a match folder (`match.json`), a round of several battles, or one battle.
pub fn replay_any(dir: &Path) -> Result<Vec<Group>, String> {
    if is_match(dir) {
        replay_match(dir)
    } else if is_round(dir) {
        replay_round(dir)
    } else {
        Ok(vec![Group { what: String::new(), rel: String::new(), kind: Kind::Battle, checks: replay(dir)?, notes: vec![] }])
    }
}

fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{rel}/{name}")
    }
}

/// What replaying one battle's folder found.
struct Played {
    /// Each file, and whether it came out the same.
    checks: Vec<(String, bool)>,
    /// The new neutral summary.json.
    made: Value,
    /// The summary.json it was played from.
    summary: Value,
    /// The seed in its map.json.
    map_seed: Option<u64>,
    /// The sha256 of `scripts/west.js` and `scripts/east.js` (None for a built-in bot, which has no script).
    scripts: [Option<String>; 2],
}

/// The battle folder `base/rel`. `in_round`: the battle is one of a match round (`rounds/k/b/`), whose side views the
/// runner always writes, with the map seed left out (design 3.3). Otherwise the side views are checked when the folder
/// has them, and the map seed is left out when their `map.json` leaves it out.
fn replay_battle(base: &Path, rel: &str, in_round: bool) -> Result<Played, String> {
    let summary = read_host_json(base, join(rel, "summary.json"))?;
    if summary.get("pov").and_then(|p| p.as_str()) != Some("neutral") {
        return Err("only a neutral record (with both bots) can be played again".into());
    }
    let bot = |k: &str| summary["bots"][k].as_str().map(String::from).ok_or(format!("summary: bots.{k} missing"));
    let (west, east) = (bot("west")?, bot("east")?);
    let seed = summary["seed"].as_u64().ok_or("summary: seed missing")?;
    let round = summary["round"].as_u64().unwrap_or(1) as u32;
    let score = [summary["score"]["west"].as_u64().unwrap_or(0) as u32, summary["score"]["east"].as_u64().unwrap_or(0) as u32];
    let (map, rules) = load::map_bb1(&read_host_json(base, join(rel, "map.json"))?)?;
    if let Some(ms) = map.seed {
        let fresh = generate(&rules, ms);
        if fresh.walls != map.walls || fresh.starts != map.starts {
            return Err(format!("map.json differs from the map its seed {ms} makes"));
        }
    }
    let mut scripts = vec![];
    let mut shas: [Option<String>; 2] = [None, None];
    let mut mk = |n: &str, slot: usize| -> Result<Box<dyn crate::api::Controller>, String> {
        if let Some((_, hash)) = n.split_once(':') {
            // a script (`js:` or a house bot's name, then its hash): the copy beside the record, checked against the hash
            let name = format!("scripts/{}.js", SIDES[slot]);
            let p = base.join(join(rel, &name));
            let src = read_host_bytes(base, join(rel, &name), READ_MAX).map_err(|e| format!("{}: {e}", p.display()))?;
            if Script::hash_name(&src)[3..] != *hash {
                return Err(format!("{} is not the script {n} that played", p.display()));
            }
            shas[slot] = Some(runner::sha_hex(&src));
            scripts.push(name);
            return Ok(Box::new(Script::new(n, &src, Limits::BB1)));
        }
        crate::bots::by_name(n).ok_or(format!("unknown bot {n:?}"))
    };
    let ctl = [mk(&west, 0)?, mk(&east, 1)?];
    let mut rec = Battle::new(&rules, &map, ctl, seed, round, score).run();
    rec.meta.rounds = summary["rounds"].as_u64().unwrap_or(0) as u32;
    rec.meta.battle = summary["battle"].as_u64().unwrap_or(0) as u32;
    rec.meta.battles = summary["battles"].as_u64().unwrap_or(0) as u32;
    let mut made = files(&rec, Pov::Neutral);
    let neutral: Value = serde_json::from_str(&made[1].1).map_err(|e| format!("the new summary.json: {e}"))?;
    // the sides' views, as `battle --sides [--secret-map]` writes them
    if in_round || SIDES.iter().any(|s| host_dir(base, join(rel, s)).is_ok()) {
        let secret = in_round || SIDES.iter().find_map(|s| read_host_json(base, join(rel, &format!("{s}/map.json"))).ok()).is_some_and(|m| m["seed"].is_null());
        let mut side_rec = rec.clone();
        if secret {
            side_rec.map.seed = None;
        }
        for (slot, s) in SIDES.iter().enumerate() {
            made.extend(files(&side_rec, Pov::Side(slot)).into_iter().map(|(n, b)| (format!("{s}/{n}"), b)));
        }
    }
    let (mut out, mut expected) = compare(base, rel, made);
    out.extend(scripts.iter().map(|s| (s.clone(), true)));
    expected.extend(scripts);
    out.extend(unexpected(base, rel, &expected));
    Ok(Played { checks: out, made: neutral, summary, map_seed: map.seed, scripts: shas })
}

/// A round of several battles (`rounds/k/` with `summary.json` of format `bb1-round/1` and `1/`, `2/`, ...): each
/// battle as `replay` checks it (`"battle b"`), then the round's own files (`"round"`): its summary.json and summary.md
/// made again from the new battles, and anything else in the folder.
pub fn replay_round(dir: &Path) -> Result<Vec<Group>, String> {
    round(dir, "", "").map(|r| r.0)
}

/// The round folder `base/rel`: the groups (named after `name`: `<name> battle b`, and `<name>`, or `battle b` and
/// `round` when `name` is empty), each battle's replay, and the round's new summary.json.
fn round(base: &Path, rel: &str, name: &str) -> Result<(Vec<Group>, Vec<Played>, Value), String> {
    // the battles are the folders 1/, 2/, ... (not the round's summary.json, which is checked below)
    let n = (1..).take_while(|b| host_file(base, join(rel, &format!("{b}/summary.json"))).is_ok()).count();
    if n == 0 {
        return Err(format!("{}: no battle folders (1/, 2/, ...)", base.join(rel).display()));
    }
    let label = |what: &str| if name.is_empty() { what.to_string() } else { format!("{name} {what}") };
    let mut groups = vec![];
    let mut played = vec![];
    for b in 1..=n {
        let at = label(&format!("battle {b}"));
        let p = replay_battle(base, &join(rel, &b.to_string()), true).map_err(|e| format!("{at}: {e}"))?;
        groups.push(Group { what: at, rel: join(rel, &b.to_string()), kind: Kind::Battle, checks: p.checks.clone(), notes: vec![] });
        played.push(p);
    }
    // the round's files, as the runner's `play_round` writes them
    let battles: Vec<Value> = played.iter().map(|p| p.made.clone()).collect();
    let first = &battles[0];
    let k = first["round"].as_u64().unwrap_or(0) as u32;
    let rounds = first["rounds"].as_u64().unwrap_or(0) as u32;
    let score = [first["score"]["west"].as_u64().unwrap_or(0) as u32, first["score"]["east"].as_u64().unwrap_or(0) as u32];
    let summary = runner::round_summary(k, rounds, score, &battles);
    let made = vec![
        ("summary.json".to_string(), serde_json::to_string_pretty(&summary).unwrap() + "\n"),
        ("summary.md".to_string(), runner::round_md(&summary, None)),
    ];
    let (mut checks, mut expected) = compare(base, rel, made);
    expected.extend((1..=n).map(|b| b.to_string()));
    checks.extend(unexpected(base, rel, &expected));
    groups.push(Group { what: if name.is_empty() { "round".into() } else { name.to_string() }, rel: rel.to_string(), kind: Kind::Round, checks, notes: vec![] });
    Ok((groups, played, summary))
}

/// Whether `dir` is a round of several battles: its summary.json has format `bb1-round/1`, or it has a battle folder
/// `1/` and no replay.json of its own (a round whose summary.json was changed or lost).
pub fn is_round(dir: &Path) -> bool {
    read_host_json(dir, "summary.json").is_ok_and(|v| v["format"] == "bb1-round/1")
        || (host_file(dir, "1/summary.json").is_ok() && std::fs::symlink_metadata(dir.join("replay.json")).is_err())
}

/// Whether `dir` is a match folder: it has `match.json`.
pub fn is_match(dir: &Path) -> bool {
    host_file(dir, "match.json").is_ok()
}

/// A whole match folder: every round that result.json lists (each battle and the round's own files, as `replay_round`
/// checks them; a round of one battle from before three battles a round is checked as one battle), then the group
/// `match`: the facts that tie the rounds to `match.json` and `result.json`.
pub fn replay_match(dir: &Path) -> Result<Vec<Group>, String> {
    let m = read_host_json(dir, "match.json")?;
    if std::fs::symlink_metadata(dir.join("result.json")).is_err() {
        return Err(format!("{}: no result.json (a match is replayed once it is finished)", dir.display()));
    }
    let res = read_host_json(dir, "result.json")?;
    let seed = m["seed"].as_u64().ok_or("match.json: seed missing")?;
    let maps: Vec<u64> = m["maps"].as_array().ok_or("match.json: maps missing")?.iter().map(|x| x.as_u64().ok_or("match.json: a map seed is not a number")).collect::<Result<_, _>>()?;
    let rounds = m["deal"]["rounds"].as_u64().ok_or("match.json: deal.rounds missing")? as u32;
    // a deal from before three battles a round has no `battles`: one battle, in rounds/k/ itself
    let n = m["deal"]["battles"].as_u64().unwrap_or(1) as u32;
    let entries: Vec<Value> = res["rounds"].as_array().cloned().unwrap_or_default();
    let mut groups = vec![];
    let mut facts = vec![];
    // the engine and guest hashes cover their source, so a change that plays the same (a comment) changes them too: a
    // different one is a note, and the files decide. When they differ, it is the first thing to look at.
    let mut notes = vec![];
    for (k, now) in [("engine_sha256", crate::versions::engine_sha256()), ("guest_sha256", crate::sandbox::guest_sha256())] {
        match m["versions"][k].as_str() {
            Some(v) if v != now => notes.push(format!("match.json versions.{k} is {}…, this binary's is {}… (the files decide)", v.chars().take(12).collect::<String>(), &now[..12])),
            Some(_) => {}
            None => notes.push(format!("match.json has no versions.{k}")),
        }
    }
    same(&mut facts, "match.json: a map for every round".into(), &json!(maps.len() >= rounds as usize), &json!(true));
    same(&mut facts, "result.json: at most the deal's rounds".into(), &json!(entries.len() <= rounds as usize), &json!(true));
    if res["label"] == "rated" {
        same(&mut facts, "result.json: a rated match played every round".into(), &json!(entries.len()), &json!(rounds));
    }
    // rounds/ holds the rounds result.json lists, and nothing else
    let mut extra: Vec<(String, Option<FileType>)> = match host_dir(dir, "rounds") {
        Ok(d) => std::fs::read_dir(d).map_err(|e| format!("rounds: {e}"))?.flatten().map(|e| (e.file_name().to_string_lossy().to_string(), e.file_type().ok())).collect(),
        // a match that ended before its first round has none
        Err(_) if entries.is_empty() && std::fs::symlink_metadata(dir.join("rounds")).is_err() => vec![],
        Err(e) => {
            facts.push((format!("rounds/ ({})", why(&e)), false));
            vec![]
        }
    };
    extra.retain(|(x, _)| !(1..=entries.len()).any(|k| *x == k.to_string()));
    extra.sort_by(|a, b| a.0.cmp(&b.0));
    for (x, t) in extra {
        facts.push((format!("rounds/{x}{} (not a round result.json lists)", t.map(kind).unwrap_or_default()), false));
    }
    let mut score = [0u32; 2];
    let mut whole = true;
    // the sha256 of the script that played each side's round (side index, round), from the round's first battle
    let mut script_of: std::collections::BTreeMap<(usize, u32), Option<String>> = std::collections::BTreeMap::new();
    for (i, entry) in entries.iter().enumerate() {
        let k = i as u32 + 1;
        // side A is west in rounds 1, 3, 5 (design 3.4)
        let west = if k % 2 == 1 { 0 } else { 1 };
        let order = [west, 1 - west];
        let rel = format!("rounds/{k}");
        let before = [score[order[0]], score[order[1]]];
        let found = if host_file(dir, format!("{rel}/1/summary.json")).is_ok() {
            round(dir, &rel, &format!("round {k}")).map(|(g, p, s)| (g, p, s, true))
        } else {
            replay_battle(dir, &rel, true).map_err(|e| format!("round {k}: {e}")).map(|p| {
                let s = runner::round_summary(k, rounds, before, std::slice::from_ref(&p.made));
                (vec![Group { what: format!("round {k}"), rel: rel.clone(), kind: Kind::Battle, checks: p.checks.clone(), notes: vec![] }], vec![p], s, false)
            })
        };
        let (gs, played, summary, new_layout) = match found {
            Ok(x) => x,
            Err(e) => {
                facts.push((why(&e), false));
                whole = false;
                continue;
            }
        };
        groups.extend(gs);
        same(&mut facts, format!("round {k}: the deal's number of battles"), &json!(played.len()), &json!(n));
        for (b, p) in played.iter().enumerate() {
            let b = b as u32 + 1;
            let at = if new_layout { format!("round {k} battle {b}") } else { format!("round {k}") };
            let s = &p.summary;
            let num = |k: &str| json!(s[k].as_u64().unwrap_or(0));
            same(&mut facts, format!("{at}: the seed the match seed gives"), &s["seed"], &json!(runner::battle_seed(seed, k, b)));
            same(&mut facts, format!("{at}: the map seed of the match's round {k}"), &json!(p.map_seed), &json!(maps.get(i)));
            same(&mut facts, format!("{at}: round"), &num("round"), &json!(k));
            same(&mut facts, format!("{at}: rounds"), &num("rounds"), &json!(rounds));
            // the runner numbers the battles only when a round has more than one
            let (eb, en) = if n > 1 { (b, n) } else { (0, 0) };
            same(&mut facts, format!("{at}: battle"), &num("battle"), &json!(eb));
            same(&mut facts, format!("{at}: battles"), &num("battles"), &json!(en));
            same(&mut facts, format!("{at}: the score before round {k}"), &s["score"], &json!({"west": before[0], "east": before[1]}));
            for (slot, &x) in order.iter().enumerate() {
                if b == 1 {
                    script_of.insert((x, k), p.scripts[slot].clone());
                }
                let want = res["sides"][SIDE_NAMES[x]]["scripts"].as_array().into_iter().flatten().find(|e| e["round"] == k).map_or(Value::Null, |e| e["sha256"].clone());
                same(&mut facts, format!("{at}: scripts/{}.js is side {}'s round-{k} script in result.json (sha256)", SIDES[slot], SIDE_NAMES[x]), &json!(p.scripts[slot]), &want);
            }
        }
        // result.json's entry for the round, made again from the new battles
        let want = if new_layout { runner::round_entry(k, order, &summary) } else { old_entry(k, order, &played[0].made) };
        same(&mut facts, format!("round {k}: result.json rounds[{i}]"), entry, &want);
        if let Some(w) = summary["result"]["winner"].as_str() {
            score[if w == "west" { order[0] } else { order[1] }] += 1;
        }
    }
    if whole {
        same(&mut facts, "result.json score".into(), &res["score"], &json!({"A": score[0], "B": score[1]}));
        let winner = if entries.is_empty() || res["label"] == "void" {
            Value::Null
        } else if score[0] != score[1] {
            json!(SIDE_NAMES[if score[0] > score[1] { 0 } else { 1 }])
        } else {
            json!("draw")
        };
        same(&mut facts, "result.json winner".into(), &res["winner"], &winner);
    }
    // the hand-ins result.json names are the scripts that played: every entry, not only the first use of a path (a
    // kept script is named again in later rounds, and the gauntlet reads the files by these paths)
    for (x, name) in SIDE_NAMES.iter().enumerate() {
        let house = m["sides"][name]["kind"] == "house";
        // a path's actual sha256, read once
        let mut read: Vec<(&str, Result<String, String>)> = vec![];
        // the runner writes one entry per round played and side: each names a round that was played, once
        let mut named: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        for e in res["sides"][name]["scripts"].as_array().into_iter().flatten() {
            let (Some(p), Some(sha)) = (e["script"].as_str(), e["sha256"].as_str()) else {
                facts.push((format!("side {name}: a script in result.json with no path or sha256: {e}"), false));
                continue;
            };
            // a number that does not fit a round number is no round (it must not wrap to one)
            let round = e["round"].as_u64().and_then(|k| u32::try_from(k).ok());
            match round {
                Some(k) if (1..=entries.len() as u32).contains(&k) => {
                    if !named.insert(k) {
                        facts.push((format!("side {name}: result.json names round {k} twice ({p})"), false));
                        continue;
                    }
                }
                _ => {
                    facts.push((format!("side {name}: {p} names round {}, which is not a round that was played", e["round"]), false));
                    continue;
                }
            }
            if p.starts_with("house:") {
                // a house bot has no file to read: its entry is tied to the script that played the round (the copy in
                // the round's battle folders, which the battle's own check ties to the hash its record names)
                if !house {
                    facts.push((format!("side {name}: {p} in result.json, but match.json says the side is not a house bot"), false));
                    continue;
                }
                // the bot match.json names for the side
                if let Some(bot) = m["sides"][name]["bot"].as_str().filter(|bot| p != format!("house:{bot}")) {
                    facts.push((format!("side {name}: {p} in result.json, but match.json says the side is house:{bot}"), false));
                    continue;
                }
                let have = round.and_then(|k| script_of.get(&(x, k))).and_then(|s| s.as_deref());
                match have {
                    Some(have) => same(&mut facts, format!("side {name}: {p} in round {}: the sha256 result.json gives it", round.unwrap_or(0)), &json!(have), &json!(sha)),
                    None => facts.push((format!("side {name}: {p} names round {}, which has no script to compare", round.unwrap_or(0)), false)),
                }
                continue;
            }
            if house {
                facts.push((format!("side {name}: {p} in result.json, but match.json says the side is a house bot (its entries are house:...)"), false));
                continue;
            }
            let again = read.iter().any(|(q, _)| *q == p);
            if !again {
                read.push((p, read_host_bytes(dir, p, READ_MAX).map(|b| runner::sha_hex(&b))));
            }
            let what = if again { format!("{p} (round {}): the sha256 result.json gives it", round.unwrap_or(0)) } else { format!("{p}: the sha256 result.json gives it") };
            match &read.iter().find(|(q, _)| *q == p).unwrap().1 {
                Ok(have) => same(&mut facts, what, &json!(have), &json!(sha)),
                Err(err) => facts.push((format!("{p} ({})", why(err)), false)),
            }
        }
    }
    groups.push(Group { what: "match".into(), rel: String::new(), kind: Kind::Match, checks: facts, notes });
    Ok(groups)
}

/// result.json's entry for a round of one battle, as the runner wrote it before three battles a round.
fn old_entry(k: u32, order: [usize; 2], battle: &Value) -> Value {
    let r = &battle["result"];
    let ab = |v: &Value| json!({SIDE_NAMES[order[0]]: v["west"], SIDE_NAMES[order[1]]: v["east"]});
    json!({
        "round": k, "west": SIDE_NAMES[order[0]], "east": SIDE_NAMES[order[1]],
        "winner": r["winner"].as_str().map(|w| SIDE_NAMES[if w == "west" { order[0] } else { order[1] }]),
        "how": r["how"], "ticks": r["ticks"], "armour": ab(&r["armour"]), "margin": r["margin"],
    })
}

/// A check that the folder's value `got` is `want` (what the match gives), named `what`; a failed one shows both.
fn same(facts: &mut Vec<(String, bool)>, what: String, got: &Value, want: &Value) {
    if got == want {
        facts.push((what, true));
    } else {
        facts.push((format!("{what} (the folder has {got}, the match gives {want})"), false));
    }
}

/// A read error, short: a refusal's reason without the rule's text, or the error.
fn why(e: &str) -> String {
    if is_refusal(e) {
        format!("refused: {}", e.split(" (refused").next().unwrap_or(e))
    } else {
        e.to_string()
    }
}

/// What a folder entry that is not a plain file or folder is, for its name (` (a symbolic link)`), or nothing.
fn kind(t: FileType) -> String {
    let k = if t.is_symlink() {
        "a symbolic link"
    } else if t.is_fifo() {
        "a FIFO"
    } else if t.is_socket() {
        "a socket"
    } else if t.is_block_device() || t.is_char_device() {
        "a device"
    } else {
        return String::new();
    };
    format!(" ({k})")
}

/// Each made file against the one in `base/rel`, and the names compared.
fn compare(base: &Path, rel: &str, made: Vec<(String, String)>) -> (Vec<(String, bool)>, Vec<String>) {
    let mut out = vec![];
    let mut names = vec![];
    for (name, body) in made {
        match read_host_bytes(base, join(rel, &name), READ_MAX) {
            Ok(old) => out.push((name.clone(), old == body.as_bytes())),
            // something is there, but the host-file rule refused it (a link, a FIFO, a linked folder on the way)
            Err(e) if is_refusal(&e) && std::fs::symlink_metadata(base.join(join(rel, &name))).is_ok() => out.push((format!("{name} ({})", why(&e)), false)),
            Err(_) => out.push((format!("{name} (missing)"), false)),
        }
        names.push(name);
    }
    (out, names)
}

/// Every file under `base/rel` that is not in `expected` (files, or folders checked on their own, relative to it),
/// every folder with nothing expected in it, and anything that is not a plain file or folder. Links are not followed.
fn unexpected(base: &Path, rel: &str, expected: &[String]) -> Vec<(String, bool)> {
    fn walk(base: &Path, root: &str, sub: &str, expected: &[String], out: &mut Vec<String>) {
        let Ok(d) = host_dir(base, join(root, sub)) else { return };
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut entries: Vec<(String, Option<FileType>)> = rd.flatten().map(|e| (e.file_name().to_string_lossy().to_string(), e.file_type().ok())).collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, t) in entries {
            let r = join(sub, &name);
            if expected.iter().any(|e| *e == r) {
                continue;
            }
            match t {
                Some(t) if t.is_dir() && expected.iter().any(|e| e.starts_with(&format!("{r}/"))) => walk(base, root, &r, expected, out),
                Some(t) if t.is_dir() => out.push(format!("{r}/")),
                Some(t) => out.push(format!("{r}{}", kind(t))),
                None => out.push(r),
            }
        }
    }
    let mut out = vec![];
    walk(base, rel, "", expected, &mut out);
    out.into_iter().map(|n| (format!("{n} (not made by the runner)"), false)).collect()
}
