//! Replaying a record gives byte-identical output.
use battlebench::engine::play;
use battlebench::map::generate;
use battlebench::record::{files, write, Pov};
use battlebench::replay::replay;
use battlebench::rules::Rules;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn replaying_a_record_is_byte_identical() {
    let rules = Rules::BB1;
    for (seed, bots) in [(1u64, ["seeker", "sentry"]), (2, ["sentry", "seeker"]), (3, ["chaos", "seeker"]), (4, ["seeker", "seeker"])] {
        let map = generate(&rules, seed * 7);
        let rec = play(&rules, &map, bots, seed, 1).unwrap();
        let dir = tmp(&format!("replay-{seed}"));
        write(&dir, &rec, Pov::Neutral).unwrap();
        let res = replay(&dir).unwrap();
        assert_eq!(res.len(), 10);
        for (name, same) in res {
            assert!(same, "seed {seed}: {name} differs on replay");
        }
        // and a second run in this process gives the same bytes for every point of view
        let again = play(&rules, &map, bots, seed, 1).unwrap();
        for pov in [Pov::Neutral, Pov::Side(0), Pov::Side(1)] {
            assert_eq!(files(&rec, pov), files(&again, pov));
        }
    }
}

#[test]
fn a_changed_record_is_caught() {
    let rules = Rules::BB1;
    let map = generate(&rules, 5);
    let rec = play(&rules, &map, ["seeker", "sentry"], 5, 1).unwrap();
    let dir = tmp("replay-tampered");
    write(&dir, &rec, Pov::Neutral).unwrap();
    let full = format!(",{},", rules.armour);
    let t = std::fs::read_to_string(dir.join("ticks.csv")).unwrap().replacen(&full, ",99,", 1);
    std::fs::write(dir.join("ticks.csv"), t).unwrap();
    let res = replay(&dir).unwrap();
    assert!(res.iter().any(|(n, same)| n == "ticks.csv" && !same));
}

#[test]
fn a_battle_with_side_views_is_checked_whole() {
    // `battle --sides --secret-map` as a match round writes it: the neutral record, and each side's view without the
    // map seed. replay makes all 30 files again; a changed side file, a lost one and an extra one each fail by name.
    let rules = Rules::BB1;
    let map = generate(&rules, 9);
    let rec = play(&rules, &map, ["seeker", "sentry"], 9, 2).unwrap();
    let dir = tmp("replay-sides");
    write(&dir, &rec, Pov::Neutral).unwrap();
    let mut side = rec.clone();
    side.map.seed = None;
    for (slot, s) in ["west", "east"].into_iter().enumerate() {
        write(&dir.join(s), &side, Pov::Side(slot)).unwrap();
    }
    let res = replay(&dir).unwrap();
    assert_eq!(res.len(), 30);
    assert!(res.iter().all(|r| r.1), "{res:?}");
    let bad = |res: Vec<(String, bool)>| res.into_iter().filter(|r| !r.1).map(|r| r.0).collect::<Vec<_>>();
    let p = dir.join("east/summary.md");
    let old = std::fs::read(&p).unwrap();
    std::fs::write(&p, [old.as_slice(), b"x"].concat()).unwrap();
    assert_eq!(bad(replay(&dir).unwrap()), ["east/summary.md"]);
    std::fs::write(&p, &old).unwrap();
    std::fs::remove_file(dir.join("west/orders.csv")).unwrap();
    std::fs::write(dir.join("west/notes.txt"), "x").unwrap();
    assert_eq!(bad(replay(&dir).unwrap()), ["west/orders.csv (missing)", "west/notes.txt (not made by the runner)"]);
}

#[test]
fn side_views_hide_the_enemys_private_data() {
    let rules = Rules::BB1;
    let map = generate(&rules, 11);
    let rec = play(&rules, &map, ["chaos", "seeker"], 11, 1).unwrap();
    let f: std::collections::BTreeMap<String, String> = files(&rec, Pov::Side(1)).into_iter().collect();
    // chaos (west) throws now and then; the east view must not show west's errors, orders or marks
    assert!(!f["events.jsonl"].contains("\"error\""));
    assert!(f["orders.csv"].starts_with("tick,drive,"));
    assert_eq!(f["orders.csv"].lines().count(), rec.ticks.len() + 1);
    assert!(!f["summary.json"].contains("chaos") && !f["summary.json"].contains("seeker"));
    assert!(f["ticks.csv"].lines().nth(1).unwrap().contains(",me,"));
    let n: std::collections::BTreeMap<String, String> = files(&rec, Pov::Neutral).into_iter().collect();
    assert!(n["events.jsonl"].contains("\"error\""));
    // every JSON file parses
    for (name, body) in n.iter().chain(f.iter()) {
        if name.ends_with(".json") {
            serde_json::from_str::<serde_json::Value>(body).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        if name.ends_with(".jsonl") {
            for l in body.lines() {
                serde_json::from_str::<serde_json::Value>(l).unwrap();
            }
        }
    }
}

#[test]
fn show_draws_a_record() {
    let rules = Rules::BB1;
    let map = generate(&rules, 31);
    let rec = play(&rules, &map, ["seeker", "sentry"], 31, 1).unwrap();
    let dir = tmp("show");
    write(&dir, &rec, Pov::Neutral).unwrap();
    write(&dir.join("east"), &rec, Pov::Side(1)).unwrap();
    assert!(rec.ticks.len() > 200);
    let s = battlebench::show::show_record(&dir, 100, 200, 50).unwrap();
    assert!(s.starts_with("tick 100 (0:05.0)  west W @ ("), "{s}");
    assert_eq!(s.lines().filter(|l| l.starts_with(" 0 ") || l.starts_with("23 ")).count(), 2 * 3);
    let e = battlebench::show::show_record(&dir.join("east"), 100, 100, 1).unwrap();
    assert!(e.starts_with("tick 100 (0:05.0)  you @ (36.50, "), "{e}");
    assert!(e.contains("@ you  E enemy"));
}

/// The sha256 of a record's ten files (name, then bytes, in the order `files` gives them).
fn record_hash(rec: &battlebench::engine::Record) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for (name, body) in files(rec, Pov::Neutral) {
        h.update(name.as_bytes());
        h.update(body.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_record_has_the_hash_it_had_when_the_engine_was_frozen() {
    // `replay` proves the code agrees with itself. This number was written down once, so a change that alters a battle
    // (the engine, the map generator, the rules, the record's text) fails here, and is a new bb1 on purpose.
    let rules = Rules::BB1;
    let map = generate(&rules, 7);
    let rec = play(&rules, &map, ["seeker", "sentry"], 1, 1).unwrap();
    assert_eq!(record_hash(&rec), "602a4a8d07e414bc27fb870a21a615dff9de7e3cc1ec172b8a03d5fb90ed657d");
}
