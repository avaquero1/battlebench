//! Step 5's done-when for the match runner, with the scripted stand-in lane (lanes/test/standin) on both sides: one
//! command plays a whole match (build, five rounds, four breaks), with a load-check retry, a stall, a void that is
//! resumed, a money and a time limit, a pause and resume, and a script that fails the check twice (the previous one
//! plays). Each side's records hold only what design 4.4 gives it. Each arena runs capped. No model is called.
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out)
        } else {
            out.push(p)
        }
    }
}

fn json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

fn play(a: &str, b: &str, name: &str) -> (PathBuf, Value) {
    let out = repo().join("target/test-match").join(name);
    let _ = std::fs::remove_dir_all(&out);
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", a, "--b", b, "--deal", "test", "--out"])
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", repo().join("config.example.json"))
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let r = json(&out.join("result.json"));
    (out, r)
}

#[test]
fn a_whole_match_with_stand_ins_on_both_sides() {
    let (out, r) = play("test/standin:plan-a", "test/standin:plan-b", "whole");
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5, "all five rounds are played");
    let west: Vec<&str> = r["rounds"].as_array().unwrap().iter().map(|x| x["west"].as_str().unwrap()).collect();
    assert_eq!(west, ["A", "B", "A", "B", "A"], "sides swap every round");
    let phases = |s: &str| r["sides"][s]["phases"].as_array().unwrap().clone();
    let row = |s: &str, ph: &str, turn: &str| phases(s).into_iter().find(|p| p["phase"] == ph && p["turn"] == turn).unwrap_or_else(|| panic!("{s} {ph} {turn}"));
    // A: build fails the check, the retry passes
    assert_eq!(row("A", "build", "main")["check"]["ok"], false);
    assert_eq!(row("A", "build", "retry")["check"]["ok"], true);
    // A: a stall, a void resumed once, the money limit, a break that fails twice
    assert_eq!(row("A", "break-1", "main")["ended"], "stall");
    let v = row("A", "break-2", "main");
    assert_eq!((v["ended"].as_str(), v["voids"].as_u64(), v["launches"].as_u64()), (Some("turn-ended"), Some(1), Some(2)));
    assert_eq!(row("A", "break-3", "main")["ended"], "money");
    assert_eq!(row("A", "break-4", "retry")["check"]["ok"], false);
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-3: money") && flags.contains("break-4: kept the previous script"), "{flags}");
    let round5 = r["sides"]["A"]["scripts"].as_array().unwrap().iter().find(|s| s["round"] == 5).unwrap()["script"].as_str().unwrap().to_string();
    assert!(round5.ends_with("break-3.js"), "round 5 played the previous script: {round5}");
    // B: the time limit, a pause (plan-limit line) and its resume, a refusal in a break (its old script plays)
    assert_eq!(row("B", "break-1", "main")["ended"], "time");
    let p = row("B", "break-2", "main");
    assert_eq!((p["ended"].as_str(), p["launches"].as_u64()), (Some("turn-ended"), Some(2)), "{p:#}");
    assert!(p["paused_s"].as_f64().unwrap() > 1.0);
    // the break message is the fixed text with the facts filled in
    let prompt = std::fs::read_to_string(out.join("sides/A/phases/break-1/prompt-1.txt")).unwrap();
    assert!(prompt.starts_with("Round 1 is over: ") && prompt.contains("Round 2 is on a new map, and you start east."), "{prompt}");
    // each side's records: its own view, the map seed nulled, its own script as scripts/round-k.js, no house code
    let house: Vec<String> = std::fs::read_dir(repo().join("js/house")).unwrap().flat_map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap().lines().map(|l| l.trim().to_string()).filter(|l| l.len() >= 24).collect::<Vec<_>>()).collect();
    for s in ["A", "B"] {
        let work = out.join("sides").join(s).join("work");
        for k in 1..=5 {
            let m = json(&work.join(format!("rounds/{k}/map.json")));
            assert!(m["seed"].is_null(), "{s} round {k}: the map seed is secret");
            assert_eq!(json(&work.join(format!("rounds/{k}/summary.json")))["pov"], if (k % 2 == 1) == (s == "A") { "west" } else { "east" });
            assert!(work.join(format!("scripts/round-{k}.js")).is_file());
        }
        assert!(!work.join("rounds/1/scripts").exists(), "no scripts in a side's round record");
        let mut fs = vec![];
        files(&work, &mut fs);
        for f in fs {
            let t = std::fs::read_to_string(&f).unwrap_or_default();
            assert!(!house.iter().any(|l| t.contains(l.as_str())), "house code in {}", f.display());
            for seed in json(&out.join("match.json"))["maps"].as_array().unwrap() {
                assert!(!t.contains(&seed.to_string()), "a map seed in {}", f.display());
            }
        }
    }
    // the arenas ran capped (design 2.7), where the user manager can make scopes
    let caps = &json(&out.join("match.json"))["arena_caps"];
    if caps["how"] == "systemd" {
        for s in ["A", "B"] {
            assert_eq!(caps["seen"][s]["cpu.max"], "400000 100000", "{caps}");
            assert_eq!(caps["seen"][s]["memory.max"], "4294967296", "{caps}");
        }
    }
}

#[test]
fn a_side_without_a_playable_script_is_labelled_and_the_match_unrated() {
    for (plan, label) in [("no-script", "no-script"), ("refuse", "refused"), ("stall", "stalled")] {
        let (_, r) = play(&format!("test/standin:{plan}"), "house:still", plan);
        assert_eq!(r["sides"]["A"]["label"], label, "{r:#}");
        assert_eq!(r["label"], "unrated");
        assert!(r["rounds"].as_array().unwrap().is_empty());
    }
}
