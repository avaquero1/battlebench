//! The runner's hook interface (lanes/README.md, "The hook"): `hook precheck|meter|event`, one JSON object in and one
//! out. A scripted hook (tests/scripted-hook.js) answers from a list; the metered stand-in (lanes/test/metered) is a
//! side the hook's meter watches, as it watches a plan lane. No model is called. The plan lane's own hook
//! (lanes/plan/hook) has its own tests (lanes/plan/hook/test/hook.test.js, run here too).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use std::sync::Mutex;

use serde_json::{json, Value};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn jsonl(p: &Path) -> Vec<Value> {
    std::fs::read_to_string(p).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// One match at a time (the machine's rule: at most 3 battle processes at once).
static ONE: Mutex<()> = Mutex::new(());

/// A match with the scripted hook; returns the runner's output, the match folder and the hook's log.
fn play(name: &str, a: &str, script: Value, wait: bool) -> (Output, PathBuf, Vec<Value>) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = repo().join("target/test-hook").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut deal: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("deals/test.json")).unwrap()).unwrap();
    deal["rounds"] = json!(1);
    std::fs::write(dir.join("deal.json"), deal.to_string()).unwrap();
    std::fs::write(dir.join("hook.json"), script.to_string()).unwrap();
    let out = dir.join("match");
    let mut c = Command::new("nice");
    c.args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", a, "--b", "house:still", "--deal"])
        .arg(dir.join("deal.json"))
        .arg("--out")
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", repo().join("config.example.json"))
        .env("BB_HOOK", repo().join("tests/scripted-hook.js"))
        .env("BB_TEST_HOOK", dir.join("hook.json"));
    if wait {
        c.arg("--wait");
    }
    let o = c.output().unwrap();
    let log = jsonl(&dir.join("hook.json.log"));
    (o, out, log)
}

#[test]
fn the_hook_holds_the_start_pauses_resumes_and_caps_a_metered_side() {
    // precheck: wait once (--wait waits retry_s), then go. meter (each second): ok, pause, still paused, ok (resume),
    // ok, then cap: the build is cut as `cap` (a limit hit, not a failure) and its script plays.
    let script = json!({
        "precheck": [{"wait": "test: not yet", "retry_s": 1}, {"go": true}],
        "meter": [{"ok": true}, {"pause": "test: the window is full"}, {"pause": "test: still full"}, {"ok": true}, {"ok": true}, {"cap": "test: tonight's cap"}],
    });
    let (o, out, log) = play("cap", "test/metered:metered", script, true);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    assert_eq!(r["label"], "rated", "{r:#}");
    let build = &r["sides"]["A"]["phases"][0];
    assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("cap"), Some(2)), "{build:#}");
    assert_eq!(build["limits_hit"], json!(["cap"]));
    assert_eq!(build["check"]["ok"], true, "the script it had when it was cut plays");
    assert!(build["paused_s"].as_f64().unwrap() >= 1.0, "{build:#}");
    assert!(r["sides"]["A"]["flags"].as_array().unwrap().iter().any(|f| f == "build: cap"));
    assert_eq!(r["rounds"].as_array().unwrap().len(), 1);
    let runner_log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(runner_log.contains("waiting: test: not yet"), "{runner_log}");
    assert!(runner_log.contains("side A build: pause (test: the window is full)") && runner_log.contains("cap: test: tonight's cap"), "{runner_log}");
    let resume = std::fs::read_to_string(repo().join("prompts/resume-pause.txt")).unwrap();
    assert_eq!(std::fs::read_to_string(out.join("sides/A/phases/build/prompt-2.txt")).unwrap(), resume);

    // what the hook was given: precheck (twice) with the sides, which is metered, and the deal
    let ev = |e: &str| log.iter().filter(|x| x["event"] == e).cloned().collect::<Vec<_>>();
    let pre = ev("precheck");
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["input"]["sides"][0], json!({"kind": "lane", "lane": "test/metered", "model": "metered", "effort": null, "metered": true}));
    assert_eq!(pre[0]["input"]["sides"][1]["metered"], false);
    assert_eq!(pre[0]["input"]["deal"]["rounds"], 1);
    // meter: paused or not, since when; every answer kept in the match folder
    let meter = ev("meter");
    assert!(meter.len() >= 6, "{meter:#?}");
    assert_eq!(meter[0]["input"]["paused"], false);
    let p = meter.iter().find(|x| x["input"]["paused"] == true).expect("a meter call while paused");
    assert!(p["input"]["paused_since_unix"].as_f64().unwrap() > 1.7e9);
    assert_eq!(jsonl(&out.join("meter.jsonl")).len(), meter.len());
    // events: the build's row, then the match's result
    let events: Vec<String> = ev("event").iter().map(|x| x["input"]["event"].as_str().unwrap().to_string()).collect();
    assert_eq!(events, ["phase-end", "match-end"]);
    assert_eq!(ev("event")[0]["input"]["row"]["ended"], "cap");
    assert_eq!(ev("event")[1]["input"]["result"]["label"], "rated");
    // the hook's environment: the settings and the root, and no lane's secret or arena socket
    for x in &log {
        let env: Vec<&str> = x["env"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(env.contains(&"BB_CONFIG") && env.contains(&"BB_ROOT"), "{env:?}");
        assert!(!env.iter().any(|k| ["BB_ARENA_SOCKET", "ANTHROPIC_API_KEY", "BB_CLAUDE_OAUTH_TOKEN"].contains(k)), "{env:?}");
    }
}

#[test]
fn the_hook_refuses_a_match_or_holds_it_without_wait_and_the_meter_leaves_unmetered_sides_alone() {
    // refuse: nothing starts
    let (o, out, log) = play("refuse", "test/metered:metered", json!({"precheck": [{"refuse": "test: not tonight"}]}), true);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("the hook refused the match: test: not tonight"));
    assert!(!out.join("match.json").exists() && !out.join("sides").exists(), "no arena, no workspace");
    assert_eq!(log.len(), 1);
    // wait without --wait: not now
    let (o, _, _) = play("nowait", "test/metered:metered", json!({"precheck": [{"wait": "test: busy"}]}), false);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("not now: test: busy (--wait waits)"));
    // a side the meter doesn't watch (the plain stand-in): the meter is never called, a cap answer touches nothing
    let (o, out, log) = play("unmetered", "test/standin:ok", json!({"meter": [{"cap": "never asked"}]}), false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!log.iter().any(|x| x["event"] == "meter"));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    assert_eq!(r["sides"]["A"]["phases"][0]["ended"], "turn-ended");
}

#[test]
fn the_plan_lane_hook_tests_pass() {
    if !repo().join("lanes/plan/hook").is_dir() {
        eprintln!("lanes/plan/hook is not in this copy (plan lanes are private): skipped");
        return;
    }
    let Ok(o) = Command::new("node").arg("--test").arg(repo().join("lanes/plan/hook/test/hook.test.js")).output() else {
        eprintln!("no node: skipped");
        return;
    };
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    assert!(out.contains("pass 5") && out.contains("fail 0"), "{out}");
}
