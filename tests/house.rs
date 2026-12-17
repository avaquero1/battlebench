//! The house bots play full battles, the trivial tricks (spinning in place, driving in circles,
//! camping a corner, camping the middle) lose to `hunter`, a house battle replays byte for byte, and the tuning
//! overrides parse. The ladder itself is measured by `battlebench series` (tuning.md), not here: it takes minutes.
//!
//! The battles run in one test, 2 at a time, so with the replay test beside them at most 3 run at once.
use battlebench::api::Outcome;
use battlebench::engine::Battle;
use battlebench::house::{HOUSE, TRICKS};
use battlebench::map::{generate, Recipe};
use battlebench::record::{write, Pov};
use battlebench::replay::replay;
use battlebench::rules::{fixed, Rules};
use battlebench::sandbox::{controller, Limits};
use battlebench::series;
use std::path::PathBuf;

mod common;

const MAPS: [u64; 8] = [11, 22, 33, 44, 55, 66, 77, 88];

#[test]
fn house_bots_play_and_tricks_lose_to_hunter() {
    let rules = Rules::BB1;
    let recipe = Recipe::BB1;

    // Each house bot plays a full battle against the strongest one here (hunter when all six are here; and that one
    // against itself) from both sides, without one failed tick, and stays far inside the ops budget.
    let top = common::top_bot();
    let pairs: Vec<(String, String)> = HOUSE.iter().map(|b| (b.to_string(), top.to_string())).collect();
    let games = series::run(&rules, &recipe, &pairs, &[MAPS[0]], 2, &|_| {}).unwrap();
    assert_eq!(games.len(), 2 * HOUSE.len());
    for g in &games {
        assert_eq!(g.errors, [0, 0], "{} v {}: failed ticks", g.a, g.b);
        assert!(g.ticks > 0 && g.ticks <= rules.max_ticks);
        assert!(g.ops[0] < Limits::BB1.tick_ops / 10 && g.ops[1] < Limits::BB1.tick_ops / 10, "{} v {}: mean ops {:?}", g.a, g.b, g.ops);
    }

    // The tricks lose to hunter: on 8 maps from both sides, hunter wins at least 15 of 16 against each.
    if !common::have_bots("tricks lose to hunter", &["hunter"]) {
        return;
    }
    let pairs: Vec<(String, String)> = TRICKS.iter().map(|t| ("hunter".to_string(), t.to_string())).collect();
    let games = series::run(&rules, &recipe, &pairs, &MAPS, 2, &|_| {}).unwrap();
    for t in TRICKS {
        let gs: Vec<_> = games.iter().filter(|g| g.b == t).collect();
        let wins = gs.iter().filter(|g| g.winner == 1).count();
        eprintln!("hunter v {t}: {wins} of {} won", gs.len());
        assert!(wins >= 15, "hunter won only {wins} of {} against {t}", gs.len());
    }
}

#[test]
fn a_house_battle_replays_byte_identical() {
    if !common::have_bots("house replay", &["hunter", "sniper"]) {
        return;
    }
    let rules = Rules::BB1;
    let map = generate(&rules, 31);
    let (w, _) = controller("hunter").unwrap();
    let (e, esrc) = controller("sniper").unwrap();
    let rec = Battle::new(&rules, &map, [w, e], 31, 1, [0, 0]).run();
    assert!(rec.orders.iter().all(|o| o.outcome == Outcome::Ok));
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("house-replay");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, &rec, Pov::Neutral).unwrap();
    // the scripts go beside the record, as `battlebench battle` puts them
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("scripts/west.js"), battlebench::house::source("hunter").unwrap()).unwrap();
    std::fs::write(dir.join("scripts/east.js"), esrc.unwrap()).unwrap();
    assert!(rec.meta.bots[0].starts_with("hunter:") && rec.meta.bots[1].starts_with("sniper:"));
    for (name, same) in replay(&dir).unwrap() {
        assert!(same, "{name} differs on replay");
    }
    // a script that doesn't match its name is refused
    std::fs::write(dir.join("scripts/west.js"), battlebench::house::source("rush").unwrap()).unwrap();
    assert!(replay(&dir).is_err());
}

#[test]
fn tuning_overrides_parse() {
    assert_eq!(fixed("0.45", 3), Ok(450));
    assert_eq!(fixed("-3", 1), Ok(-30));
    assert_eq!(fixed(".5", 3), Ok(500));
    assert!(fixed("0.0001", 3).is_err() && fixed("1e3", 3).is_err() && fixed("", 3).is_err());
    let r = Rules::BB1.with("reload=15,shell_speed=0.5,hull_turn=2.5,zone_final=16:8:24:16").unwrap();
    assert_eq!((r.reload, r.shell_speed, r.hull_turn, r.zone_final), (15, 500, 25, [16000, 8000, 24000, 16000]));
    assert!(Rules::BB1.with("reload").is_err());
    assert!(Rules::BB1.with("speed=1").is_err());
    assert!(Rules::BB1.with("shell_speed=0.401").is_err(), "4 equal sub-steps");
    assert!(Rules::BB1.with("zone_final=16:8:25:16").is_err(), "centred");
    assert_eq!(Rules::BB1.with("").unwrap(), Rules::BB1);
    let c = Recipe::BB1.with("pieces=9-12,centre=0/2,cover=100-200,open=250-600,path=33").unwrap();
    assert_eq!((c.pieces, c.centre_block, c.cover, c.open, c.path_min), ((9, 12), (0, 2), (100, 200), (250, 600), 33));
    assert!(Recipe::BB1.with("walls=3").is_err());
    // tuning numbers for a house bot go in before its code
    let s = battlebench::house::source("rush@lo=4;hi=8").unwrap();
    assert!(s.starts_with("globalThis.TUNE = {lo: 4, hi: 8};\n"));
    assert!(battlebench::house::source("nobody").is_none());
}
