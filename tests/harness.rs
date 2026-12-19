//! The harness in every report (neutral-harness design 7). The harness is a variable of a result, so a lane names it in
//! lane.json and the runner copies it into match.json and result.json; the replay page, the stat sheet, the summary and the
//! season page and report show it; a cell is `harness:model:effort`, so two harnesses are two players and a harness
//! through two lanes is one. Folders from before the field read as design 7.2 says.
//!
//! The first test plays a real match of two stand-in lanes with two different harness fields (no model, no money). The
//! others write match folders by hand, as tests/report_stats.rs does, so they are quick.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use battlebench::harness::Harness;
use serde_json::{json, Value};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn base(name: &str) -> PathBuf {
    let d = repo().join("target/test-harness").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn json_of(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

fn bb(args: &[&str], config: &Path) -> Output {
    Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", config)
        .env_remove("BB_HOOK")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn ok(args: &[&str], config: &Path) -> String {
    let o = bb(args, config);
    assert!(o.status.success(), "{args:?}: {}", text(&o));
    text(&o)
}

/// A settings file whose views go under the test's own folder.
fn settings(name: &str) -> (PathBuf, PathBuf) {
    let dir = base(name);
    let mut v = json_of(&repo().join("config.example.json"));
    v["views"] = dir.join("views").to_str().unwrap().into();
    let f = dir.join("settings.json");
    std::fs::write(&f, v.to_string()).unwrap();
    (f, dir)
}

/// A stand-in on the lane `test/standin` against one on `test/standin-b` (another harness), played once for this file.
fn played() -> &'static (PathBuf, PathBuf) {
    static M: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    M.get_or_init(|| {
        let (config, dir) = settings("two-harnesses");
        let m = dir.join("matches/two-harnesses");
        ok(&["match", "--a", "test/standin:ok", "--b", "test/standin-b:ok", "--deal", "test", "--id", "two-harnesses", "--out", m.to_str().unwrap()], &config);
        (m, config)
    })
}

#[test]
fn a_match_of_two_harnesses_records_and_shows_both_everywhere() {
    let (m, _) = played();
    // match.json: what each lane declares
    let mj = json_of(&m.join("match.json"));
    assert_eq!(mj["sides"]["A"]["harness"]["name"], "standin");
    assert_eq!((mj["sides"]["B"]["harness"]["name"].as_str(), mj["sides"]["B"]["harness"]["version"].as_str()), (Some("standin-b"), Some("2")));
    // result.json: the same, and the version each lane wrote in lane-info.json (what it really ran)
    let rj = json_of(&m.join("result.json"));
    let (ha, hb) = (&rj["sides"]["A"]["spec"]["harness"], &rj["sides"]["B"]["spec"]["harness"]);
    assert_eq!((ha["name"].as_str(), ha["version"].as_str(), ha["seen"].as_str()), (Some("standin"), Some("1"), Some("1")));
    assert_eq!((hb["name"].as_str(), hb["version"].as_str(), hb["seen"].as_str()), (Some("standin-b"), Some("2"), Some("2.0.1")));
    assert_eq!(hb["label"], "stand-in B 2.0.1", "the page says the version the lane ran");
    let flags = |s: &str| rj["sides"][s]["flags"].as_array().unwrap().iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>();
    assert!(!flags("A").iter().any(|f| f.starts_with("harness:")), "{:?}", flags("A"));
    assert!(flags("B").iter().any(|f| f.starts_with("harness: the lane declares stand-in B 2 and ran 2.0.1")), "a declared version that is not the one that ran is flagged: {:?}", flags("B"));
    // summary.md: "model · harness (lane)"
    let md = std::fs::read_to_string(m.join("summary.md")).unwrap();
    assert!(md.contains("- Side A: ok · stand-in 1 (test/standin)") && md.contains("- Side B: ok · stand-in B 2.0.1 (test/standin-b)"), "{md}");

    // the replay: data, side cards and the page for readers without scripts
    let (page, data) = battlebench::viewer::match_page(m).unwrap();
    assert_eq!(data["sides"][0]["how"], "stand-in lane (no model)");
    assert_eq!(data["sides"][1]["how"], "stand-in B 2.0.1");
    assert_eq!(data["sides"][1]["harness"]["name"], "standin-b");
    assert_eq!((data["sides"][0]["cell"].as_str(), data["sides"][1]["cell"].as_str()), (Some("standin:ok"), Some("standin-b:ok")));
    assert!(page.contains("Harness: ") && page.contains("stand-in lane (no model)") && page.contains("stand-in B 2.0.1"), "the plain summary names both harnesses");

    // the stat sheet: a Harness row with both, and the context of each phase
    let (sheet, _, sdata) = battlebench::sheet::render(m, None).unwrap();
    assert_eq!((sdata["sides"]["A"]["harness"]["name"].as_str(), sdata["sides"]["B"]["harness"]["name"].as_str()), (Some("standin"), Some("standin-b")));
    assert!(sheet.contains("<div class=\"cap\">Harness</div>"), "a Harness row");
    assert!(sheet.contains("stand-in 1") && sheet.contains("stand-in B 2.0.1") && sheet.contains("the lane declares stand-in B 2") || sheet.contains("the lane declares 2"), "both harnesses and the declared version of B");
    let b0 = &sdata["sides"]["B"]["breaks"][0];
    assert_eq!(b0["phase"], "build");
    assert!(b0["context"]["requests"].as_u64().unwrap() >= 1 && b0["context"]["first"].as_u64().unwrap() >= 2000, "context of the first request: {b0}");
    assert_eq!((b0["trims"].as_u64(), b0["compactions"].as_u64()), (Some(0), Some(0)));
    assert!(sheet.contains("Context: 2\u{202f}000 → 2\u{202f}000 tokens over 1 request · no compactions · no trims"), "the context line of the build");

    // the season page and report: two cells, a Harness column
    let (config, dir) = settings("two-harnesses-season");
    let out = dir.join("out");
    ok(&["report", m.to_str().unwrap(), "--out", out.to_str().unwrap(), "--gauntlet", "none", "--resamples", "50"], &config);
    let r = json_of(&out.join("season-ratings.json"));
    assert_eq!(r["cells"]["standin:ok"]["harness"]["name"], "stand-in");
    assert_eq!(r["cells"]["standin-b:ok"]["harness"]["versions"], json!(["2.0.1"]));
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("<th>Harness</th>") && page.contains("stand-in B 2.0.1"), "{page}");
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    assert!(md.contains("| Cell | Harness |") && md.contains("stand-in B 2.0.1"), "{md}");
}

#[test]
fn a_folder_from_before_the_field_reads_as_its_lane_meant() {
    // the played match, with its harness fields taken out as an older runner never wrote them
    let (m, config) = played();
    let (_, dir) = settings("old-folder");
    let old = dir.join("old");
    copy_tree(m, &old);
    for f in ["match.json", "result.json"] {
        let mut v = json_of(&old.join(f));
        for slot in ["A", "B"] {
            let side = if f == "match.json" { &mut v["sides"][slot] } else { &mut v["sides"][slot]["spec"] };
            side.as_object_mut().unwrap().remove("harness");
            if f == "match.json" {
                side.as_object_mut().unwrap().remove("lane_json");
            }
        }
        std::fs::write(old.join(f), v.to_string()).unwrap();
    }
    let (page, data) = battlebench::viewer::match_page(&old).unwrap();
    // the lane test/standin-b is read as the stand-in, as design 7.2 says (`test/*`)
    assert_eq!(data["sides"][1]["harness"]["name"], "standin");
    assert_eq!(data["sides"][1]["harness"]["inferred"], true);
    assert!(page.contains("Harness: "), "{page}");
    let (sheet, _, _) = battlebench::sheet::render(&old, None).unwrap();
    assert!(sheet.contains("worked out from the lane"), "an old folder's harness is marked as worked out");
    let _ = config;
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_tree(&src, &dst);
        } else if e.file_type().unwrap().is_file() {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

// ---- match folders written by hand -----------------------------------------------------------------------------

fn house(bot: &str) -> Value {
    json!({"kind": "house", "bot": bot})
}

/// A model side as a runner with the field writes it.
fn side(lane: &str, harness: Value, model: &str, effort: &str) -> Value {
    json!({"kind": "lane", "lane": lane, "model": model, "effort": effort, "harness": harness})
}

fn claude_code() -> Value {
    json!({"name": "claude-code", "version": "2.1.300", "key": "claude-code", "label": "Claude Code 2.1.300"})
}

fn bbn() -> Value {
    json!({"name": "bbn", "version": "1", "key": "bbn-1", "label": "Battle Bench harness 1"})
}

/// A rated match folder: the sides' specs, each round's winner ("A", "B"). `old_lane_json` is kept in match.json's sides, as
/// a runner before the field kept the lane's file.
fn fake_match(dir: &Path, id: &str, specs: [Value; 2], winners: &[&str], usd: [f64; 2]) -> PathBuf {
    let d = dir.join(id);
    std::fs::create_dir_all(&d).unwrap();
    let m = json!({"id": id, "deal": {"name": "bb1"}, "versions": {"pack": "p1"}, "sides": {"A": specs[0], "B": specs[1]}});
    std::fs::write(d.join("match.json"), m.to_string()).unwrap();
    let rounds: Vec<Value> = winners.iter().enumerate().map(|(i, w)| json!({"round": i + 1, "winner": w})).collect();
    let (a, b) = (winners.iter().filter(|w| **w == "A").count(), winners.iter().filter(|w| **w == "B").count());
    let side = |spec: &Value, usd: f64| {
        let house = spec["kind"] == "house";
        json!({"spec": spec, "label": if house { "house" } else { "completed" }, "usd": usd, "flags": [], "phases": [], "scripts": []})
    };
    let r = json!({
        "id": id, "label": "rated", "score": {"A": a, "B": b}, "winner": if a > b { "A" } else if b > a { "B" } else { "draw" },
        "rounds": rounds, "ended": "2026-12-17T10:00:00Z", "sides": {"A": side(&specs[0], usd[0]), "B": side(&specs[1], usd[1])},
    });
    std::fs::write(d.join("result.json"), r.to_string()).unwrap();
    d
}

fn report(dirs: &[&PathBuf], out: &Path) -> Value {
    let config = repo().join("config.example.json");
    let mut args = vec!["report".to_string()];
    args.extend(dirs.iter().map(|d| d.to_str().unwrap().to_string()));
    args.extend(["--out", out.to_str().unwrap(), "--gauntlet", "none", "--resamples", "100"].map(String::from));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    ok(&a, &config);
    json_of(&out.join("season-ratings.json"))
}

#[test]
fn one_model_in_two_harnesses_is_two_players_with_two_ratings() {
    let dir = base("two-players");
    let m = dir.join("matches");
    let cc = || side("api-key/claude", claude_code(), "claude-opus-5-5", "medium");
    let nb = || side("api-key/neutral-claude", bbn(), "claude-opus-5-5", "medium");
    // Opus 5.5 medium in Claude Code and in bbn each play the house bot still; then they meet
    let a = fake_match(&m, "cc-still", [cc(), house("still")], &["A", "A", "A", "B"], [2.7, 0.0]);
    let b = fake_match(&m, "bbn-still", [nb(), house("still")], &["A", "B", "A", "A"], [2.5, 0.0]);
    let c = fake_match(&m, "cc-bbn", [cc(), nb()], &["A", "B", "A", "B", "A"], [2.8, 2.4]);
    let r = report(&[&a, &b, &c], &dir.join("out"));
    let cells = r["cells"].as_object().unwrap();
    let (kc, kn) = ("claude-code:claude-opus-5-5:medium", "bbn-1:claude-opus-5-5:medium");
    assert!(cells.contains_key(kc) && cells.contains_key(kn), "{:?}", cells.keys().collect::<Vec<_>>());
    let (rc, rn) = (cells[kc]["rating"].as_f64().unwrap(), cells[kn]["rating"].as_f64().unwrap());
    assert!((rc - rn).abs() > 1.0, "two ratings, not one: {rc} and {rn}");
    assert_eq!(cells[kc]["harness"]["name"], "Claude Code");
    assert_eq!(cells[kn]["harness"]["name"], "Battle Bench harness 1");
    assert_eq!(cells[kc]["harness"]["versions"], json!(["2.1.300"]));
    // the same name in the table would read as one player: the harness is in it
    let md = std::fs::read_to_string(dir.join("out/season.md")).unwrap();
    assert!(md.contains("| Opus 5.5 · medium · Claude Code | Claude Code 2.1.300 |") && md.contains("| Opus 5.5 · medium · Battle Bench harness 1 | Battle Bench harness 1 |"), "{md}");
    let page = std::fs::read_to_string(dir.join("out/season.html")).unwrap();
    assert!(page.contains("<th>Harness</th>"), "a Harness column");
    assert_eq!(page.matches("data-l=\"Harness\">Claude Code 2.1.300<").count(), 1);
    assert_eq!(page.matches("data-l=\"Harness\">Battle Bench harness 1<").count(), 1);
    // each match's own line names both
    let line = |id: &str| md.lines().find(|l| l.starts_with(&format!("- {id} "))).unwrap().to_string();
    assert!(line("cc-bbn").contains("Opus 5.5 · medium · Claude Code") && line("cc-bbn").contains("Opus 5.5 · medium · Battle Bench harness 1"), "{}", line("cc-bbn"));
}

#[test]
fn one_harness_through_two_lanes_is_one_player() {
    let dir = base("two-lanes");
    let m = dir.join("matches");
    let key = side("api-key/claude", claude_code(), "claude-opus-5-5", "medium");
    let plan = side("plan/claude", claude_code(), "claude-opus-5-5", "medium");
    let a = fake_match(&m, "key-still", [key, house("still")], &["A", "A", "B"], [2.0, 0.0]);
    let b = fake_match(&m, "plan-still", [plan, house("still")], &["A", "B", "A"], [1.0, 0.0]);
    let r = report(&[&a, &b], &dir.join("out"));
    let model_cells: Vec<&String> = r["cells"].as_object().unwrap().keys().filter(|k| !k.starts_with("house:")).collect();
    assert_eq!(model_cells, ["claude-code:claude-opus-5-5:medium"], "the login route is a column, not a player");
    assert_eq!(r["cells"]["claude-code:claude-opus-5-5:medium"]["harness"]["lanes"], json!(["api-key/claude", "plan/claude"]));
    let page = std::fs::read_to_string(dir.join("out/season.html")).unwrap();
    assert!(page.contains("api-key/claude, plan/claude"), "the lanes are named");
    // the real charge is the API credit of the API-key side only, and the plan
    assert!(page.contains("API credit $2.00 + plan") || page.contains("API credit $2.0 + plan") || page.contains("API credit $2 + plan"), "{page}");
}

#[test]
fn old_folders_without_the_field_read_as_design_7_2_says() {
    let dir = base("old");
    let m = dir.join("matches");
    // as a runner from before the field wrote them: the lane's file in match.json only, no harness anywhere
    let old = |lane: &str, model: &str, version: &str| {
        let mut s = json!({"kind": "lane", "lane": lane, "model": model, "effort": "high"});
        s["lane_json"] = json!({"cli": {"version": version}});
        s
    };
    let a = fake_match(&m, "old-claude", [old("api-key/claude", "claude-x", "2.1.300"), house("still")], &["A", "A", "B"], [1.0, 0.0]);
    let b = fake_match(&m, "old-minimax", [old("plan/minimax", "MiniMax-M4", "2.1.300"), house("still")], &["A", "B", "B"], [1.0, 0.0]);
    let c = fake_match(&m, "old-codex", [old("api-key/codex", "gpt-6.2-sol", "0.178.0"), house("still")], &["A", "A", "A"], [1.0, 0.0]);
    let d = fake_match(&m, "old-standin", [json!({"kind": "lane", "lane": "test/standin", "model": "ok"}), house("still")], &["B", "B", "A"], [0.0, 0.0]);
    let r = report(&[&a, &b, &c, &d], &dir.join("out"));
    let keys: Vec<&String> = r["cells"].as_object().unwrap().keys().filter(|k| !k.starts_with("house:")).collect();
    assert_eq!(keys, ["claude-code:MiniMax-M4:high", "claude-code:claude-x:high", "codex:gpt-6.2-sol:high", "standin:ok"]);
    let md = std::fs::read_to_string(dir.join("out/season.md")).unwrap();
    assert!(md.contains("| Claude Code 2.1.300 |") && md.contains("| Codex 0.178.0 |"), "the version match.json kept: {md}");
    // the unit that reads one spec
    let h = Harness::of_spec(&json!({"kind": "lane", "lane": "api-key/codex", "model": "m"})).unwrap();
    assert_eq!((h.name.as_str(), h.version.as_str(), h.inferred), ("codex", "", true));
    assert!(Harness::of_spec(&house("rush")).is_none());
}

#[test]
fn a_ratings_file_from_before_the_field_still_rates_its_cell() {
    let dir = base("old-ratings");
    let m = dir.join("matches");
    let a = fake_match(&m, "key-still", [side("api-key/claude", claude_code(), "claude-opus-5-5", "medium"), house("still")], &["A", "A", "B"], [2.0, 0.0]);
    let ratings = dir.join("old-ratings.json");
    std::fs::write(&ratings, json!({"format": "bb1-ratings/1", "made_up": false, "fitted": "2026-12-16", "rounds": 3, "matches": 1, "zero": "still", "resamples": 100,
        "cells": {"api-key/claude:claude-opus-5-5:medium": {"rating": 123.0, "lo": 50.0, "hi": 200.0}, "house:still": {"rating": 0.0, "fixed": true}}}).to_string()).unwrap();
    let config = repo().join("config.example.json");
    let out = dir.join("out");
    ok(&["season", a.to_str().unwrap(), "--ratings", ratings.to_str().unwrap(), "--out", out.to_str().unwrap()], &config);
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("123"), "the rating the old file gave the cell shows under the new key: {page}");
}

#[test]
fn every_lane_names_its_harness_and_a_native_one_matches_its_pinned_cli() {
    let mut n = 0;
    for kind in ["api-key", "plan", "test"] {
        // the plan lanes are private: a public copy has no lanes/plan (as in tests/lane.rs and minimax_lane.rs)
        let Ok(dir) = std::fs::read_dir(repo().join("lanes").join(kind)) else {
            assert!(kind == "plan", "lanes/{kind} is missing");
            continue;
        };
        for e in dir.flatten() {
            let f = e.path().join("lane.json");
            if !f.is_file() {
                continue;
            }
            let v = json_of(&f);
            let h = Harness::from_json(&v["harness"]).unwrap_or_else(|| panic!("{}: no harness", f.display()));
            assert!(!h.version.is_empty(), "{}: no harness version", f.display());
            // Claude Code and Codex lanes run a pinned CLI: the harness version is that CLI's
            if let Some(cli) = v["cli"]["version"].as_str() {
                assert_eq!(h.version, cli, "{}: the harness version is the pinned CLI's", f.display());
                assert!(matches!(h.name.as_str(), "claude-code" | "codex"), "{}", f.display());
            }
            n += 1;
        }
    }
    // 4 api-key + 3 test lanes in a public copy; the 4 plan lanes make 11 in the private repo
    let private = repo().join("lanes/plan").is_dir();
    assert!(n >= if private { 11 } else { 7 }, "{n} lanes");
}

#[test]
fn a_lane_with_no_harness_is_refused() {
    // a lane folder copied from the stand-in with the harness field taken out
    let (config, dir) = settings("no-harness");
    let root = dir.join("root");
    copy_tree(&repo().join("lanes/test/standin"), &root.join("lanes/test/standin"));
    copy_tree(&repo().join("deals"), &root.join("deals"));
    copy_tree(&repo().join("prices"), &root.join("prices"));
    let mut v = json_of(&root.join("lanes/test/standin/lane.json"));
    v.as_object_mut().unwrap().remove("harness");
    std::fs::write(root.join("lanes/test/standin/lane.json"), v.to_string()).unwrap();
    let _ = config;
    // the loader's rule, through the runner: BB_ROOT points at the copy
    let o = Command::new(env!("CARGO_BIN_EXE_battlebench"))
        .args(["match", "--a", "test/standin:ok", "--b", "house:still", "--deal", "test", "--id", "x", "--out", dir.join("m").to_str().unwrap()])
        .env("BB_QUIET", "1")
        .env("BB_ROOT", &root)
        .env("BB_CONFIG", repo().join("config.example.json"))
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("no \"harness\""), "{}", text(&o));
}
