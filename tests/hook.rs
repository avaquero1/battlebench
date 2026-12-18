//! The runner's hook interface (lanes/README.md, "The hook"): `hook precheck|meter|hold|event`, one JSON object in and
//! one out. A scripted hook (tests/scripted-hook.js) answers from a list; the metered stand-in (lanes/test/metered) is a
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

/// A match with the scripted hook; returns the runner's output, the match folder and the hook's log. `b` is side B
/// (`house:still`, or a stand-in lane), and `deal` changes the test deal (one round unless it says otherwise).
fn play_with(name: &str, a: &str, b: &str, deal_set: Value, script: Value, wait: bool) -> (Output, PathBuf, Vec<Value>) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = repo().join("target/test-hook").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut deal: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("deals/test.json")).unwrap()).unwrap();
    deal["rounds"] = json!(1);
    for (k, v) in deal_set.as_object().unwrap() {
        deal[k] = v.clone();
    }
    std::fs::write(dir.join("deal.json"), deal.to_string()).unwrap();
    std::fs::write(dir.join("hook.json"), script.to_string()).unwrap();
    let out = dir.join("match");
    let mut c = Command::new("nice");
    c.args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", a, "--b", b, "--deal"])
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

fn play(name: &str, a: &str, script: Value, wait: bool) -> (Output, PathBuf, Vec<Value>) {
    play_with(name, a, "house:still", json!({}), script, wait)
}

fn result(out: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap()
}

#[test]
fn the_hook_holds_the_start_and_pauses_and_resumes_a_metered_side() {
    // precheck: wait once (--wait waits retry_s), then go. meter (at the build's start, then each second): ok, ok,
    // pause, still paused, ok (resume). The metered stand-in works until the pause stops it, then ends its turn.
    let script = json!({
        "precheck": [{"wait": "test: not yet", "retry_s": 1}, {"go": true}],
        "meter": [{"ok": true}, {"ok": true}, {"pause": "test: the window is full"}, {"pause": "test: still full"}, {"ok": true}],
    });
    let (o, out, log) = play("pause", "test/metered:held", script, true);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = result(&out);
    assert_eq!(r["label"], "rated", "{r:#}");
    let build = &r["sides"]["A"]["phases"][0];
    assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("turn-ended"), Some(2)), "{build:#}");
    assert_eq!(build["limits_hit"], json!([]));
    assert!(build["paused_s"].as_f64().unwrap() >= 1.0, "{build:#}");
    assert_eq!(build["held_s"], 0.0);
    assert_eq!(r["rounds"].as_array().unwrap().len(), 1);
    let runner_log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(runner_log.contains("waiting: test: not yet"), "{runner_log}");
    assert!(runner_log.contains("side A build: pause (test: the window is full)"), "{runner_log}");
    let resume = std::fs::read_to_string(repo().join("prompts/resume-pause.txt")).unwrap();
    assert_eq!(std::fs::read_to_string(out.join("sides/A/phases/build/prompt-2.txt")).unwrap(), resume);
    // the side's TASK.md is its first message's, filled with this deal's numbers
    let task = std::fs::read_to_string(out.join("sides/A/work/TASK.md")).unwrap();
    assert!(!task.contains('{') && task.contains("The match has one rounds, and all of them are played") && task.contains("a limit of 0.3 minutes and $1."), "{task}");
    assert!(std::fs::read_to_string(out.join("sides/A/phases/build/prompt-1.txt")).unwrap().ends_with(&task));
    // and its TOOLS.md lists the house bots of this copy of the code
    let tools = std::fs::read_to_string(repo().join("pack/TOOLS.md")).unwrap();
    // (and, with `tsc` only when the box has it, as the match's record says)
    let tsc = serde_json::from_str::<Value>(&std::fs::read_to_string(out.join("match.json")).unwrap()).unwrap()["environment"]["tsc"] == true;
    assert_eq!(std::fs::read_to_string(out.join("sides/A/work/TOOLS.md")).unwrap(), battlebench::pack::tools_md_for(&tools, tsc));

    // what the hook was given: precheck (twice) with the sides, which is metered, and the deal
    let ev = |e: &str| log.iter().filter(|x| x["event"] == e).cloned().collect::<Vec<_>>();
    let pre = ev("precheck");
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["input"]["sides"][0], json!({"kind": "lane", "lane": "test/metered", "model": "held", "effort": null, "metered": true, "harness": {"name": "standin", "version": "1", "key": "standin", "label": "stand-in 1"}}));
    assert_eq!(pre[0]["input"]["sides"][1]["metered"], false);
    assert_eq!(pre[0]["input"]["deal"]["rounds"], 1);
    // meter: paused or not, since when; every answer kept in the match folder
    let meter = ev("meter");
    assert!(meter.len() >= 5, "{meter:#?}");
    assert_eq!(meter[0]["input"]["paused"], false);
    let p = meter.iter().find(|x| x["input"]["paused"] == true).expect("a meter call while paused");
    assert!(p["input"]["paused_since_unix"].as_f64().unwrap() > 1.7e9);
    assert_eq!(jsonl(&out.join("meter.jsonl")).len(), meter.len());
    // events: the build's row, then the match's result
    let events: Vec<String> = ev("event").iter().map(|x| x["input"]["event"].as_str().unwrap().to_string()).collect();
    assert_eq!(events, ["phase-end", "match-end"]);
    assert_eq!(ev("event")[0]["input"]["row"]["ended"], "turn-ended");
    assert_eq!(ev("event")[1]["input"]["result"]["label"], "rated");
    // the hook's environment: the settings and the root, and no lane's secret or arena socket
    for x in &log {
        let env: Vec<&str> = x["env"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(env.contains(&"BB_CONFIG") && env.contains(&"BB_ROOT"), "{env:?}");
        assert!(!env.iter().any(|k| ["BB_ARENA_SOCKET", "ANTHROPIC_API_KEY", "BB_CLAUDE_OAUTH_TOKEN"].contains(k)), "{env:?}");
    }
}

#[test]
fn a_cap_of_ours_holds_the_whole_match_until_the_hook_lets_it_go_on_and_cuts_no_side() {
    // The limits rule (design 5.6): a plan's night window or nightly share is our limit, not the model's. Side A is
    // metered, side B is not; both work in the build. The meter answers `hold` (the night is over): both turns stop,
    // both clocks stop. The hook says wait twice, then go: both resume together with the fixed message, finish their
    // work and end their turns. No side is cut or flagged with a limit; the result and both sides flag the hold. The
    // deal allows no pauses (max_pauses 0): a hold is not one.
    let script = json!({
        "meter": [{"ok": true}, {"ok": true}, {"hold": "test: the night is over"}, {"ok": true}],
        "hold": [{"wait": "test: next night", "retry_s": 1}, {"wait": "test: still day", "retry_s": 1}, {"go": true}],
    });
    let (o, out, log) = play_with("hold", "test/metered:held", "test/standin:held", json!({"max_pauses": 0}), script, false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = result(&out);
    assert_eq!(r["label"], "rated", "{r:#}");
    for s in ["A", "B"] {
        let side = &r["sides"][s];
        assert_eq!(side["label"], "completed", "{side:#}");
        let build = &side["phases"][0];
        assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("turn-ended"), Some(2)), "side {s}: {build:#}");
        assert_eq!(build["limits_hit"], json!([]), "side {s}: no limit was hit");
        let held = build["held_s"].as_f64().unwrap();
        assert!(held >= 1.5 && build["paused_s"].as_f64().unwrap() >= held, "side {s}: {build:#}");
        // the clock stopped: working time is the time before the hold and after it, not the hold
        assert!(build["time_s"].as_f64().unwrap() < build["time_limit_s"].as_f64().unwrap(), "side {s}: {build:#}");
        let flags: Vec<&str> = side["flags"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(flags.len() == 1 && flags[0].starts_with("build: held ") && flags[0].ends_with("by our cap (test: the night is over)"), "{flags:?}");
        let ledger = std::fs::read_to_string(out.join("sides").join(s).join("phases/build/ledger.jsonl")).unwrap();
        assert!(ledger.contains(r#""why":"hold: test: the night is over""#), "{ledger}");
        let resume = std::fs::read_to_string(repo().join("prompts/resume-pause.txt")).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("sides").join(s).join("phases/build/prompt-2.txt")).unwrap(), resume);
    }
    let holds = r["holds"].as_array().unwrap();
    assert_eq!(holds.len(), 1, "{r:#}");
    assert_eq!((holds[0]["phase"].as_str(), holds[0]["why"].as_str()), (Some("build"), Some("test: the night is over")));
    assert!(holds[0]["s"].as_f64().unwrap() >= 1.5);
    let summary = std::fs::read_to_string(out.join("summary.md")).unwrap();
    assert!(summary.contains("Held by our caps, both clocks stopped, no side cut: build for "), "{summary}");
    // the season table counts no limit for a hold
    assert!(!summary.contains("cap,") && !r.to_string().contains(r#""build: cap""#));
    // both resumed at the same moment, within a poll
    let runner_log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(runner_log.contains("hold (test: the night is over): the match waits, both clocks stopped"), "{runner_log}");
    assert!(runner_log.contains("held: test: next night (asking again in 1 s)") && runner_log.contains("hold over after "), "{runner_log}");
    let at = |s: &str| runner_log.lines().find(|l| l.contains(&format!("side {s} build: lane started (launch 2"))).map(|l| l[..20].to_string()).unwrap();
    let secs = |t: String| -> i64 { t[11..13].parse::<i64>().unwrap() * 3600 + t[14..16].parse::<i64>().unwrap() * 60 + t[17..19].parse::<i64>().unwrap() };
    assert!((secs(at("A")) - secs(at("B"))).abs() <= 1, "{runner_log}");
    // the hook's hold calls: the phase, why, since when, and how long the match can still run
    let hold: Vec<&Value> = log.iter().filter(|x| x["event"] == "hold").collect();
    assert_eq!(hold.len(), 3, "{hold:#?}");
    let i = &hold[0]["input"];
    assert_eq!((i["phase"].as_str(), i["why"].as_str()), (Some("build"), Some("test: the night is over")));
    assert!(i["held_since_unix"].as_f64().unwrap() > 1.7e9);
    let left = i["left_s"].as_f64().unwrap();
    assert!(left > 6.0 + 180.0 && left <= 20.0 + 6.0 + 180.0, "the build's time left, a retry and one round of three battles: {left}");
    // while held the meter is not asked; every answer is in meter.jsonl
    let m = jsonl(&out.join("meter.jsonl"));
    assert_eq!(m.iter().filter(|x| x["event"] == "hold").count(), 3);
}

#[test]
fn a_limit_the_lane_exits_on_before_the_runner_sees_it_still_holds_or_pauses() {
    // Codex ends its turn ~0.1 s after the plan's 429, so a runner slowed by load (in a hook call, or between polls)
    // finds the lane already gone with the plan-limit line in its ledger. That is the same hold as one seen while the
    // lane runs, not the end of the turn (the Codex lane's test failed this way in a release check, 12-18). The
    // stand-in writes the line and exits at once.
    let script = json!({"meter": [{"ok": true}], "hold": [{"wait": "test: the window is empty", "retry_s": 1}, {"go": true}]});
    let (o, out, log) = play_with("hold-exit", "test/metered:hold-exit", "test/standin:held", json!({}), script, false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = result(&out);
    let runner_log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert_eq!(r["label"], "rated", "{r:#}");
    let holds = r["holds"].as_array().unwrap();
    assert_eq!(holds.len(), 1, "{r:#}\n{runner_log}");
    assert!(holds[0]["why"].as_str().unwrap().contains("usage_limit_reached"), "{holds:#?}");
    assert!(runner_log.contains("side A build: pause (hold: the lane exited on the plan's window)"), "{runner_log}");
    assert_eq!(log.iter().filter(|x| x["event"] == "hold").count(), 2, "{log:#?}");
    let resume = std::fs::read_to_string(repo().join("prompts/resume-pause.txt")).unwrap();
    for s in ["A", "B"] {
        let build = &r["sides"][s]["phases"][0];
        assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("turn-ended"), Some(2)), "side {s}: {build:#}");
        assert_eq!(build["limits_hit"], json!([]), "side {s}: {build:#}");
        assert!(build["held_s"].as_f64().unwrap() >= 0.9, "side {s}: {build:#}");
        assert_eq!(std::fs::read_to_string(out.join("sides").join(s).join("phases/build/prompt-2.txt")).unwrap(), resume);
        let ledger = std::fs::read_to_string(out.join("sides").join(s).join("phases/build/ledger.jsonl")).unwrap();
        assert!(ledger.contains(r#""type":"pause-start""#) && ledger.contains("hold: the plan's usage window"), "side {s}: {ledger}");
    }

    // a limit that is not the plan's window: a pause of the side, which resumes when the limit resets (2 s later)
    let (o, out, _) = play_with("pause-exit", "test/standin:pause-exit", "house:still", json!({}), json!({}), false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = result(&out);
    let build = &r["sides"]["A"]["phases"][0];
    assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("turn-ended"), Some(2)), "{build:#}");
    assert_eq!(build["limits_hit"], json!([]));
    assert!(build["paused_s"].as_f64().unwrap() >= 1.0 && build["held_s"] == 0.0, "{build:#}");
    assert_eq!(r["holds"], json!([]));
    let runner_log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(runner_log.contains("side A build: pause (a provider usage limit (the lane exited on it))"), "{runner_log}");
    // past the deal's max_pauses it is the side's window-out, as when the runner cuts a running lane for it
    let (o, out, _) = play_with("pause-exit-out", "test/standin:pause-exit", "house:still", json!({"max_pauses": 0}), json!({}), false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let build = &result(&out)["sides"]["A"]["phases"][0];
    assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("window-out"), Some(1)), "{build:#}");
    assert_eq!(build["limits_hit"], json!(["window-out"]));
}

#[test]
fn a_hold_due_at_a_phases_start_launches_nothing_and_a_hold_past_its_limit_voids_the_match() {
    // The meter's first answer, before any lane starts, is a hold: no lane runs until the hook says go, and then each
    // starts with its own first message (not the resume message).
    let script = json!({"meter": [{"hold": "test: outside the window"}, {"ok": true}], "hold": [{"wait": "test: later", "retry_s": 1}, {"go": true}]});
    let (o, out, _) = play_with("hold-start", "test/metered:ok", "test/standin:ok", json!({}), script, false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = result(&out);
    assert_eq!(r["label"], "rated", "{r:#}");
    for s in ["A", "B"] {
        let build = &r["sides"][s]["phases"][0];
        assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("turn-ended"), Some(1)), "{build:#}");
        assert!(build["held_s"].as_f64().unwrap() >= 0.9, "{build:#}");
        let p = std::fs::read_to_string(out.join("sides").join(s).join("phases/build/prompt-1.txt")).unwrap();
        assert!(p.starts_with(&format!("Match {}, side {s}.", r["id"].as_str().unwrap())), "{p}");
    }
    // A hold that outlasts the deal's hold_max_s: the match is void (our side failed), and no side was cut
    let script = json!({"meter": [{"ok": true}, {"hold": "test: the night is over"}], "hold": [{"wait": "test: not yet", "retry_s": 1}]});
    let (o, out, _) = play_with("hold-max", "test/metered:held", "house:still", json!({"hold_max_s": 2}), script, false);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("held longer than the deal's hold_max_s (2 s): test: the night is over"));
    let r = result(&out);
    assert_eq!(r["label"], "void", "{r:#}");
    let runner_log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(!runner_log.contains("cut (cap)") && !runner_log.contains("cut (time)"), "{runner_log}");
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
    assert!(out.contains("pass 6") && out.contains("fail 0"), "{out}");
}
