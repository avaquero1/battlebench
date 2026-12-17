//! The gauntlet (design 5.7): a script against the six house bots on every gauntlet map, from both sides; its score;
//! results kept per script and map set. One test, at most 3 battles at once.
use std::path::{Path, PathBuf};
use std::process::Command;

use battlebench::gauntlet::{self, Cache};
use battlebench::house::HOUSE;
use serde_json::Value;

mod common;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn base(name: &str) -> PathBuf {
    let d = repo().join("target/test-gauntlet").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A map set file of public seeds, as `battlebench mapset` writes them.
fn set_file(dir: &Path, maps: &[u64]) -> PathBuf {
    let f = dir.join("gauntlet.json");
    let list: Vec<String> = maps.iter().map(u64::to_string).collect();
    std::fs::write(&f, format!("{{\"format\":\"bb1-mapset/1\",\"name\":\"gauntlet\",\"maps\":[{}]}}\n", list.join(","))).unwrap();
    f
}

#[test]
fn the_gauntlet_plays_every_house_bot_on_every_map_from_both_sides() {
    let dir = base("gauntlet");
    let set = set_file(&dir, &[8000, 8001]);
    let (maps, sha) = gauntlet::read_set(&set).unwrap();
    assert_eq!((maps.len(), sha.len()), (2, 64));

    // A house bot's own script: each bot here (6 with all of them) x 2 maps x 2 sides, 4 battles against each bot.
    let n = HOUSE.len() as u32;
    let top = gauntlet::play(common::top_bot(), &maps, 3).unwrap();
    let still = gauntlet::play("still", &maps, 3).unwrap();
    for s in [&top, &still] {
        assert_eq!(s.battles, 4 * n);
        assert_eq!(s.per_bot.len(), HOUSE.len());
        assert!(HOUSE.iter().all(|b| s.per_bot[*b].iter().sum::<u32>() == 4), "{:?}", s.per_bot);
        assert!((0.0..=1.0).contains(&s.share));
    }
    // The yardstick separates the top of the ladder from the bottom.
    if common::have_bots("gauntlet: hunter above still", &["hunter"]) {
        assert!(top.share > still.share + 0.3, "hunter {} still {}", top.share, still.share);
    }
    // A draw counts half: the share is (wins + draws / 2) / battles.
    let (w, d): (u32, u32) = top.per_bot.values().fold((0, 0), |a, v| (a.0 + v[0], a.1 + v[1]));
    assert!((top.share - (w as f64 + d as f64 / 2.0) / (4 * n) as f64).abs() < 1e-9);

    // A script file is played once per map set: the second time comes from the kept results.
    let script = repo().join("pack/example/tank.js");
    let mut cache = Cache::open(&dir.join("kept.jsonl"), &set).unwrap();
    let a = cache.score(&script, 3).unwrap();
    let b = cache.score(&script, 3).unwrap();
    assert_eq!((a.clone(), cache.played), (b, 1));
    let mut again = Cache::open(&dir.join("kept.jsonl"), &set).unwrap();
    assert_eq!((again.score(&script, 3).unwrap(), again.played), (a.clone(), 0));
    // Another map set is another yardstick: played again.
    let other = set_file(&base("gauntlet-other"), &[8002]);
    let mut c2 = Cache::open(&dir.join("kept.jsonl"), &other).unwrap();
    assert_eq!(c2.score(&script, 3).unwrap().battles, 2 * n);
    assert_eq!(c2.played, 1);

    // The command prints the same score.
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "gauntlet", script.to_str().unwrap(), "--set", set.to_str().unwrap(), "--json"])
        .env("BB_CONFIG", repo().join("config.example.json"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["score"]["battles"], 4 * n);
    assert!((v["score"]["share"].as_f64().unwrap() - a.share).abs() < 1e-4);
}

#[test]
fn a_kept_result_is_used_only_for_the_same_engine_guest_and_house_bots() {
    // One kept line per version set: the script's score is played again when the versions in the line differ from this
    // build's, or when the line has none (written before they were recorded).
    let dir = base("gauntlet-versions");
    let set = set_file(&dir, &[8000]);
    let script = repo().join("pack/example/tank.js");
    let kept = dir.join("kept.jsonl");
    let mut first = Cache::open(&kept, &set).unwrap();
    first.score(&script, 3).unwrap();
    assert_eq!(first.played, 1);
    let line: Value = serde_json::from_str(std::fs::read_to_string(&kept).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(line["versions"], battlebench::versions::json());
    for k in ["engine_sha256", "guest_sha256", "house_sha256"] {
        assert_eq!(line["versions"][k].as_str().unwrap().len(), 64, "{k}");
    }
    // the same line with one hash changed, and the same line without versions: neither is used
    for other in [Some("engine_sha256"), Some("guest_sha256"), Some("house_sha256"), None] {
        let mut l = line.clone();
        match other {
            Some(k) => l["versions"][k] = "0".repeat(64).into(),
            None => {
                l.as_object_mut().unwrap().remove("versions");
            }
        }
        let f = dir.join("other.jsonl");
        std::fs::write(&f, l.to_string() + "\n").unwrap();
        let mut c = Cache::open(&f, &set).unwrap();
        c.score(&script, 3).unwrap();
        assert_eq!(c.played, 1, "a line with {other:?} changed was used");
    }
}
