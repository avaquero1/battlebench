//! The gauntlet (design 5.7): the frozen yardstick. A script plays every house bot in this copy of the code on every
//! gauntlet map, from both sides (six bots on 20 maps: 240 battles; the public copy has three). Its score is the share
//! of battles won, draws counting half. No money, a minute or two of machine time; results are kept by the script's
//! SHA-256, the map set's and the engine, guest and house bots' hashes (`versions`), so a script is played once for one
//! yardstick.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

use crate::house::HOUSE;
use crate::map::Recipe;
use crate::rules::Rules;
use crate::series::{run_seeded, Game};

/// A map set file (`bb1-mapset/1`, from `battlebench mapset`): its map seeds and the SHA-256 of its bytes.
pub fn read_set(file: &Path) -> Result<(Vec<u64>, String), String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    let maps: Vec<u64> = v["maps"].as_array().ok_or(format!("{}: no maps", file.display()))?.iter().filter_map(Value::as_u64).collect();
    if maps.is_empty() {
        return Err(format!("{}: no maps", file.display()));
    }
    Ok((maps, hex(&Sha256::digest(&bytes))))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// One script's gauntlet.
#[derive(Clone, Debug, PartialEq)]
pub struct Score {
    /// Wins, draws, losses against each house bot, in the ladder's order.
    pub per_bot: BTreeMap<String, [u32; 3]>,
    pub battles: u32,
    /// (wins + draws / 2) / battles
    pub share: f64,
    /// Ticks where the script did not answer `ok`, and its largest mean ops a tick in one battle.
    pub errors: u32,
    pub ops_max_mean: u64,
}

impl Score {
    pub fn from_games(games: &[Game]) -> Score {
        let mut per_bot: BTreeMap<String, [u32; 3]> = BTreeMap::new();
        for g in games {
            let e = per_bot.entry(g.b.clone()).or_default();
            e[match g.winner {
                1 => 0,
                0 => 1,
                _ => 2,
            }] += 1;
        }
        let battles = games.len() as u32;
        Score {
            share: share_of(&per_bot, battles),
            per_bot,
            battles,
            errors: games.iter().map(|g| g.errors[0]).sum(),
            ops_max_mean: games.iter().map(|g| g.ops[0]).max().unwrap_or(0),
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "share": (self.share * 10000.0).round() / 10000.0,
            "battles": self.battles,
            "per_bot": self.per_bot.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<_, _>>(),
            "errors": self.errors,
            "ops_max_mean": self.ops_max_mean,
        })
    }

    /// The kept line's `share` is rounded to 4 decimals for a reader, so it is not read back: the share is made again
    /// from the counts, the same way `from_games` makes it, and a kept score is the score that was played.
    pub fn from_json(v: &Value) -> Option<Score> {
        let per_bot = v["per_bot"]
            .as_object()?
            .iter()
            .map(|(k, x)| {
                let a: Vec<u32> = x.as_array()?.iter().filter_map(|n| n.as_u64().map(|n| n as u32)).collect();
                Some((k.clone(), [*a.first()?, *a.get(1)?, *a.get(2)?]))
            })
            .collect::<Option<_>>()?;
        let battles = v["battles"].as_u64()? as u32;
        Some(Score {
            share: share_of(&per_bot, battles),
            per_bot,
            battles,
            errors: v["errors"].as_u64().unwrap_or(0) as u32,
            ops_max_mean: v["ops_max_mean"].as_u64().unwrap_or(0),
        })
    }
}

/// (wins + draws / 2) / battles, from the counts: the one formula for a score made now and one read from the kept results.
fn share_of(per_bot: &BTreeMap<String, [u32; 3]>, battles: u32) -> f64 {
    let w: f64 = per_bot.values().map(|c| c[0] as f64).sum();
    let d: f64 = per_bot.values().map(|c| c[1] as f64).sum();
    if battles == 0 {
        0.0
    } else {
        (w + d / 2.0) / battles as f64
    }
}

/// Plays `script` (a .js path, or a house bot's name) against every house bot on every map, from both sides, at most
/// `threads` battles at once.
pub fn play(script: &str, maps: &[u64], threads: usize) -> Result<Score, String> {
    let pairs: Vec<(String, String)> = HOUSE.iter().map(|b| (script.to_string(), b.to_string())).collect();
    let games = run_seeded(&Rules::BB1, &Recipe::BB1, &pairs, maps, 1, threads.clamp(1, 3), &|_| {})?;
    Ok(Score::from_games(&games))
}

/// Gauntlet results kept in a JSON-lines file, one line per (script, map set, versions): `{"script_sha256",
/// "set_sha256", "versions", "score"}`. A script already in the file for this set and these versions is not played
/// again. A line without `versions` (kept before they were recorded) is not used: its engine is not known.
pub struct Cache {
    file: std::path::PathBuf,
    set_sha: String,
    maps: Vec<u64>,
    kept: BTreeMap<String, Score>,
    pub played: u32,
}

impl Cache {
    pub fn open(file: &Path, set: &Path) -> Result<Cache, String> {
        let (maps, set_sha) = read_set(set)?;
        let mut kept = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(file) {
            for line in text.lines() {
                let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                if v["set_sha256"].as_str() == Some(&set_sha) && v["versions"] == crate::versions::json() {
                    if let (Some(s), Some(sc)) = (v["script_sha256"].as_str(), Score::from_json(&v["score"])) {
                        kept.insert(s.to_string(), sc);
                    }
                }
            }
        }
        Ok(Cache { file: file.to_path_buf(), set_sha, maps, kept, played: 0 })
    }

    pub fn maps(&self) -> usize {
        self.maps.len()
    }

    /// The score of the script in `file` (played now unless kept).
    pub fn score(&mut self, file: &Path, threads: usize) -> Result<Score, String> {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let sha = hex(&Sha256::digest(&bytes));
        if let Some(s) = self.kept.get(&sha) {
            return Ok(s.clone());
        }
        let path = file.to_str().ok_or("a script path that is not UTF-8")?;
        let s = play(path, &self.maps, threads)?;
        if let Some(d) = self.file.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let line = json!({"script_sha256": sha, "set_sha256": self.set_sha, "versions": crate::versions::json(), "score": s.json()}).to_string();
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.file).map_err(|e| format!("{}: {e}", self.file.display()))?;
        writeln!(f, "{line}").map_err(|e| e.to_string())?;
        self.kept.insert(sha, s.clone());
        self.played += 1;
        Ok(s)
    }
}

/// The settings' `gauntlet` (a map set file), if set.
pub fn configured() -> Option<std::path::PathBuf> {
    let root = crate::boxes::root();
    crate::boxes::Config::load(&root).ok()?.path("/gauntlet")
}

const USAGE: &str = "battlebench gauntlet SCRIPT.js|BOT... [--set FILE] [--threads 3] [--json]
    Plays each script against the house bots of this copy of the code (six; the public copy has three) on every map
    of the gauntlet set FILE (default: the settings' \"gauntlet\"), from both sides, and prints its
    score: the share of battles won, draws counting half (design 5.7).";

pub fn main(args: &[String]) -> Result<(), String> {
    let (mut scripts, mut set, mut threads, mut as_json) = (vec![], None, 3usize, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--set" => {
                set = Some(std::path::PathBuf::from(args.get(i + 1).ok_or(USAGE)?));
                i += 1;
            }
            "--threads" => {
                threads = args.get(i + 1).ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
                i += 1;
            }
            "--json" => as_json = true,
            "-h" | "--help" => return Err(USAGE.into()),
            a if a.starts_with("--") => return Err(format!("gauntlet: unknown option {a}\n{USAGE}")),
            a => scripts.push(a.to_string()),
        }
        i += 1;
    }
    if threads > 3 {
        return Err("at most 3 battles at once".into());
    }
    if scripts.is_empty() {
        return Err(USAGE.into());
    }
    let set = set.or_else(configured).ok_or("gauntlet: no map set (--set FILE, or \"gauntlet\" in the settings)")?;
    let (maps, set_sha) = read_set(&set)?;
    for s in &scripts {
        let t0 = std::time::Instant::now();
        let score = play(s, &maps, threads)?;
        if as_json {
            println!("{}", json!({"script": s, "set_sha256": set_sha, "score": score.json()}));
        } else {
            let bots: Vec<String> = HOUSE
                .iter()
                .map(|b| {
                    let v = score.per_bot.get(*b).copied().unwrap_or_default();
                    format!("{b} {}-{}-{}", v[0], v[1], v[2])
                })
                .collect();
            println!(
                "{s}: {:.1}% of {} battles on {} maps (W-D-L: {}); {:.0} s",
                score.share * 100.0,
                score.battles,
                maps.len(),
                bots.join(", "),
                t0.elapsed().as_secs_f64()
            );
        }
    }
    Ok(())
}
