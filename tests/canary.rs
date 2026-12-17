//! The canary: one GUID in every file of the pack and in every record the writer makes (neutral and each side's
//! view), so pack text or records found in a training set can be told apart. A match's result.json carries it too
//! (tests/match.rs).
use battlebench::engine::play;
use battlebench::map::generate;
use battlebench::record::{files, Pov, CANARY, CANARY_GUID};
use battlebench::rules::Rules;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn the_canary_is_one_guid() {
    assert!(CANARY.ends_with(&format!("canary GUID {CANARY_GUID}")), "{CANARY}");
    let parts: Vec<usize> = CANARY_GUID.split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12]);
    assert!(CANARY_GUID.chars().all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
}

#[test]
fn every_pack_file_carries_the_canary() {
    let mut all = vec![];
    walk(&repo().join("pack"), &mut all);
    assert!(all.len() >= 7, "{all:?}");
    for f in all {
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains(CANARY), "{} has no canary line", f.display());
    }
}

#[test]
fn every_record_carries_the_canary() {
    let rules = Rules::BB1;
    for (seed, bots) in [(5u64, ["seeker", "sentry"]), (6, ["chaos", "seeker"])] {
        let rec = play(&rules, &generate(&rules, seed * 7), bots, seed, 1).unwrap();
        for pov in [Pov::Neutral, Pov::Side(0), Pov::Side(1)] {
            let fs = files(&rec, pov);
            let get = |n: &str| fs.iter().find(|(name, _)| name == n).map(|(_, b)| b.clone()).unwrap();
            let summary: Value = serde_json::from_str(&get("summary.json")).unwrap();
            assert_eq!(summary["canary"], CANARY, "{pov:?}");
            let replay: Value = serde_json::from_str(&get("replay.json")).unwrap();
            assert_eq!(replay["summary"]["canary"], CANARY, "{pov:?}");
        }
    }
}
