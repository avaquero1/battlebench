//! The ladder and the reports (design 5): the Bradley–Terry fit with its bootstrap on house-bot battles, and
//! `battlebench report` from a folder of real matches (house bots and a stand-in). One battle-heavy test at a time, at
//! most 3 battles at once.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use battlebench::house::HOUSE;
use battlebench::ladder::bootstrap;
use battlebench::map::Recipe;
use battlebench::report;
use battlebench::rules::Rules;
use battlebench::series;
use serde_json::Value;

mod common;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn base(name: &str) -> PathBuf {
    let d = repo().join("target/test-ladder").join(name);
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

fn run(args: &[&str], config: &Path) -> String {
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", config)
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

#[test]
fn the_fit_rates_the_six_house_bots_in_the_ladder_order() {
    if !common::have_bots("ladder order", &["still", "wander", "rush", "strafe", "sniper", "hunter"]) {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = base("house-fit");
    // Neighbour pairs of the ladder on ten maps tuning did not use, both sides: 100 battles.
    let pairs: Vec<(String, String)> = HOUSE.windows(2).map(|w| (w[1].to_string(), w[0].to_string())).collect();
    let maps: Vec<u64> = (8000..8010).collect();
    let games = series::run(&Rules::BB1, &Recipe::BB1, &pairs, &maps, 3, &|_| {}).unwrap();
    let jsonl = dir.join("house.jsonl");
    std::fs::write(&jsonl, games.iter().map(|g| g.json() + "\n").collect::<String>()).unwrap();

    let (players, games) = report::series_games(&[jsonl]).unwrap();
    assert_eq!(games.len(), 100);
    let (fixed, zero) = report::fixed(&players, None);
    assert_eq!(zero, "still");
    let r = bootstrap(players.len(), &games, &fixed, 300, report::SEED);
    let at = |b: &str| players.iter().position(|p| p == &format!("house:{b}")).unwrap();
    // tuning.md's order: still < wander < rush < strafe < sniper < hunter.
    for w in HOUSE.windows(2) {
        assert!(r.rating[at(w[0])] < r.rating[at(w[1])], "{} {} !< {} {}", w[0], r.rating[at(w[0])], w[1], r.rating[at(w[1])]);
    }
    assert_eq!((r.rating[at("still")], r.lo[at("still")], r.hi[at("still")]), (0.0, 0.0, 0.0));
    for i in 0..players.len() {
        assert!(r.lo[i] <= r.rating[i] && r.rating[i] <= r.hi[i], "{}: {} {} {}", players[i], r.lo[i], r.rating[i], r.hi[i]);
    }
    // Each step up is worth something on the Elo scale, and hunter's interval is a real one.
    assert!(r.rating[at("hunter")] > 400.0 && r.hi[at("hunter")] > r.lo[at("hunter")], "{:?}", r);
    // The same games give the same intervals (a seeded bootstrap).
    let again = bootstrap(players.len(), &games, &fixed, 300, report::SEED);
    assert_eq!((r.lo.clone(), r.hi.clone()), (again.lo, again.hi));
}

#[test]
fn one_command_makes_the_season_report_from_a_folder_of_matches() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = base("report");
    let config = repo().join("config.example.json");
    let matches = dir.join("matches");
    // House-bot matches (a chain, so every bot is linked to still) and a stand-in against still.
    for (id, a, b) in [
        ("wander-still", "house:wander", "house:still"),
        ("rush-wander", "house:rush", "house:wander"),
        ("standin-still", "test/standin:ok", "house:still"),
        ("refused", "test/standin:refuse", "house:still"),
    ] {
        run(&["match", "--a", a, "--b", b, "--deal", "test", "--id", id, "--out", matches.join(id).to_str().unwrap()], &config);
    }
    let set = set_file(&dir, &[8000]);
    let out = dir.join("views");
    let said = run(&["report", "--matches", matches.to_str().unwrap(), "--out", out.to_str().unwrap(), "--gauntlet", set.to_str().unwrap(), "--resamples", "200", "--title", "bb1 · test"], &config);
    assert!(said.contains("4 matches (3 rated, 15 rounds)"), "{said}");
    // The stand-in played five script versions (the example, then a comment more in each break): each plays once.
    assert!(said.contains("gauntlet: 1 maps; 5 script versions, 5 played now"), "{said}");

    // The ratings file: bb1-ratings/1, real (not made up), cells keyed as the season page reads them.
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("season-ratings.json")).unwrap()).unwrap();
    assert_eq!((r["format"].as_str(), r["made_up"].as_bool(), r["zero"].as_str()), (Some("bb1-ratings/1"), Some(false), Some("still")));
    assert_eq!((r["matches"].as_u64(), r["rounds"].as_u64(), r["resamples"].as_u64()), (Some(3), Some(15), Some(200)));
    let cells = r["cells"].as_object().unwrap();
    for k in ["house:still", "house:wander", "house:rush", "test/standin:ok"] {
        let c = &cells[k];
        assert!(c["lo"].as_f64().unwrap() <= c["rating"].as_f64().unwrap() && c["rating"].as_f64().unwrap() <= c["hi"].as_f64().unwrap(), "{k}: {c}");
    }
    assert_eq!(cells["house:still"]["rating"].as_f64(), Some(0.0));
    // The refusing side plays no rated round: no rating. The stand-in's scripts played the gauntlet: Build, General.
    assert!(cells.get("test/standin:refuse").is_none_or(|c| c.get("rating").is_none()));
    let ok = &cells["test/standin:ok"];
    assert!((0.0..=1.0).contains(&ok["build"].as_f64().unwrap()) && ok["general"].is_number(), "{ok}");
    assert_eq!(ok["gauntlet_versions"][0].as_array().map(Vec::len), Some(5), "{ok}");
    assert_eq!(r["gauntlet"]["maps"], 1);

    // The season page reads it: real numbers, never "made up"; the table, both rankings, the chart, cost and flags.
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    for want in ["Ratings fitted", "Raw and per dollar, side by side", "Points per $", "<svg", "Cost and time per side", "Diagnostics", "0 of 1 <span class=\"t3\">(refused)", "none (test lane)", "bb1 · test"] {
        assert!(page.contains(want), "the season page has no {want:?}");
    }
    for bad in ["made-up numbers", "No ratings file", "http://", "https://", "<script", "<img"] {
        assert!(!page.contains(bad), "the season page holds {bad:?}");
    }
    // The Markdown report: the table with intervals, the cost, the limits and the failures.
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    for want in ["## The table (design 5.8)", "| stand-in ok |", "## Cost and time per side (design 5.3)", "## Limits (design 5.6)", "stand-in refuse: completed 0 of 1 (refused)", "- rush-wander (rated"] {
        assert!(md.contains(want), "the report has no {want:?}\n{md}");
    }
    // The gauntlet's results are kept: a second report plays nothing.
    let again = run(&["report", "--matches", matches.to_str().unwrap(), "--out", out.to_str().unwrap(), "--gauntlet", set.to_str().unwrap(), "--resamples", "200"], &config);
    assert!(again.contains("gauntlet: 1 maps; 5 script versions, 0 played now"), "{again}");
    // `battlebench season` alone finds the ratings file beside its page.
    run(&["season", "--matches", matches.to_str().unwrap(), "--out", out.to_str().unwrap()], &config);
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("Ratings fitted") && !page.contains("No ratings file"));
}
