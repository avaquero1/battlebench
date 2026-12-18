//! The break story (src/breaks.rs): fixed tool-log fixtures of a Claude Code lane (stream-json, with times) and a Codex
//! lane (plain tool lines and Codex's events, no times) in a made-up match folder. The extractor sorts every call, ties
//! the arena's battles to their phase, gives the same bytes twice and only reads the folder; an arena log of the older
//! form (no times) falls back to the commands.
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use battlebench::breaks;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn lines(v: &[Value]) -> String {
    v.iter().map(|x| x.to_string() + "\n").collect()
}

fn bash(id: &str, cmd: &str) -> Value {
    json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": cmd}})
}

fn assistant(msg: &str, content: Vec<Value>) -> Value {
    json!({"type": "assistant", "message": {"id": msg, "role": "assistant", "content": content}})
}

fn result(id: &str, at: &str) -> Value {
    json!({"type": "user", "timestamp": at, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
}

fn ledger(ts: &[&str]) -> String {
    lines(&ts.iter().map(|t| json!({"t": t, "type": "request", "model": "m", "tokens": {"input": 1, "output": 10}})).collect::<Vec<_>>())
}

fn row(phase: &str, slot: &str, secs: f64, usd: f64) -> Value {
    json!({"phase": phase, "turn": "main", "time_s": secs, "handed_in": format!("sides/{slot}/handed-in/{phase}.js"),
           "ledger": {"usd": usd, "requests": 2, "thinking": 5, "tokens": {"output": 100, "input": 10, "cacheRead": 1000, "cacheWrite_5m": 50}}})
}

const NOTE_LONG: &str = "Kept the script. The record shows both tanks dodged at mid range and the round went to time. \
My aim lead was right in practice, and the ghost battle of round 1 came out the same as the round, so a change would \
be a guess. I tried a closer range in self-play against my last version and it lost more than it won, so I kept the \
distance as it was and wrote nothing new into tank.js for this round, which is why the script is unchanged now.";

/// A made-up finished match: side A on a Claude lane (a build and one break), side B on a Codex lane (a build).
fn fixture(name: &str, new_arena_log: bool) -> (PathBuf, Value) {
    let d = repo().join("target/test-breaks").join(name);
    let _ = std::fs::remove_dir_all(&d);
    // side A, the build: read the docs; write tank.js and a simulator and run it; practice in a loop
    put(&d, "sides/A/phases/build/lane.log", "2026-12-17T10:00:00.000Z claude -p (box pid 1, build main)\n2026-12-17T10:01:30.000Z claude exited 0\n");
    put(&d, "sides/A/phases/build/ledger.jsonl", &ledger(&["2026-12-17T10:00:05.000Z", "2026-12-17T10:00:20.000Z", "2026-12-17T10:01:00.000Z", "2026-12-17T10:01:30.000Z"]));
    put(&d, "sides/A/phases/build/lane.out", &lines(&[
        json!({"type": "system", "subtype": "init"}),
        assistant("m1", vec![bash("t1", "cd /work; cat TASK.md API.md | head -40")]),
        result("t1", "2026-12-17T10:00:06.000Z"),
        assistant("m2", vec![json!({"type": "tool_use", "id": "t2", "name": "Write", "input": {"file_path": "/work/tank.js", "content": "x"}})]),
        assistant("m2", vec![bash("t3", "cat > sim.js <<'EOF'\nconst n = +process.argv[2];\nEOF\nnode sim.js 40")]),
        result("t2", "2026-12-17T10:00:21.000Z"),
        result("t3", "2026-12-17T10:00:50.000Z"),
        assistant("m3", vec![bash("t4", "for b in hunter sniper; do echo \"== $b\"; timeout 100 arena series --vs $b --maps 5 | head -3; done")]),
        result("t4", "2026-12-17T10:01:20.000Z"),
        assistant("m4", vec![json!({"type": "text", "text": "Done."})]),
        json!({"type": "result", "subtype": "success"}),
    ]));
    // side A, break 1: the record, a ghost, self-play, a check and the note
    put(&d, "sides/A/phases/break-1/lane.log", "2026-12-17T10:10:00.000Z claude --resume x (box pid 2, break-1 main)\n");
    put(&d, "sides/A/phases/break-1/ledger.jsonl", &ledger(&["2026-12-17T10:10:04.000Z", "2026-12-17T10:10:30.000Z", "2026-12-17T10:10:40.000Z"]));
    put(&d, "sides/A/phases/break-1/lane.out", &lines(&[
        assistant("b1", vec![bash("u1", "cat rounds/1/summary.md; arena ghost --round 1 | head -2; arena battle --vs versions/v1.js --map 2")]),
        result("u1", "2026-12-17T10:10:10.000Z"),
        assistant("b2", vec![bash("u2", "arena check | head -1; make it-so")]),
        result("u2", "2026-12-17T10:10:31.000Z"),
        assistant("b3", vec![json!({"type": "text", "text": "Kept it."})]),
    ]));
    put(&d, "sides/A/handed-in/build.js", "function tick(v) {\n  return {};\n}\n");
    put(&d, "sides/A/handed-in/break-1.js", "function tick(v) {\n  return {};\n}\n");
    put(&d, "sides/A/work/notes/round-1.md", NOTE_LONG);
    let log = if new_arena_log {
        format!(
            "arena: listening on /run/arena/arena.sock (4 battles at once, 3600 ticks a second each); {}\n{}\n{}\n{}\n{}\n",
            breaks::LOG_SAYS_KIND,
            breaks::arena_line(10, "series", Some(&breaks::Against::House("hunter".into())), breaks::parse_iso("2026-12-17T10:01:05.000Z").unwrap()),
            breaks::arena_line(10, "series", Some(&breaks::Against::House("sniper".into())), breaks::parse_iso("2026-12-17T10:01:19.000Z").unwrap()),
            breaks::arena_line(1, "ghost", Some(&breaks::Against::Ghost(1)), breaks::parse_iso("2026-12-17T10:10:08.000Z").unwrap()),
            breaks::arena_line(1, "battle", Some(&breaks::Against::File("versions/v1.js".into())), breaks::parse_iso("2026-12-17T10:10:09.000Z").unwrap()),
        )
    } else {
        "arena: listening on /run/arena/arena.sock (4 battles at once, 3600 ticks a second each); counts practice battles\narena: played 10 battles\narena: played 10 battles\narena: played 1 battle\narena: played 1 battle\n".to_string()
    };
    put(&d, "sides/A/logs/arena.log", &log);
    // side B, a Codex build: plain tool lines before Codex's own events, and no times
    put(&d, "sides/B/phases/build/lane.log", "2026-12-17T10:00:00.000Z codex exec (box pid 3, build main)\n");
    put(&d, "sides/B/phases/build/ledger.jsonl", &ledger(&["2026-12-17T10:00:09.000Z"]));
    put(&d, "sides/B/phases/build/lane.out", &lines(&[
        json!({"type": "thread.started", "thread_id": "th-1"}),
        json!({"type": "turn.started"}),
        json!({"type": "tool_use", "name": "Bash", "input": {"command": "arena series --vs rush --maps 3"}}),
        json!({"type": "item.started", "item": {"id": "item_0", "type": "command_execution", "command": "/usr/bin/bash -lc 'arena series --vs rush --maps 3'", "status": "in_progress"}}),
        json!({"type": "item.completed", "item": {"id": "item_0", "type": "command_execution", "command": "/usr/bin/bash -lc 'arena series --vs rush --maps 3'", "exit_code": 0, "status": "completed"}}),
        json!({"type": "tool_use", "name": "Edit", "input": {"file_path": "/work/tank.js"}}),
        json!({"type": "item.completed", "item": {"id": "item_1", "type": "file_change", "changes": [{"path": "/work/tank.js", "kind": "update"}], "status": "completed"}}),
        json!({"type": "tool_use", "name": "Bash", "input": {"command": "python3 analyse.py rounds/1 && arena check"}}),
        json!({"type": "item.completed", "item": {"id": "item_2", "type": "agent_message", "text": "done"}}),
        json!({"type": "turn.completed", "usage": {"input_tokens": 1, "output_tokens": 2}}),
    ]));
    put(&d, "sides/B/handed-in/build.js", "function tick(v) {\n  return { fire: true };\n}\n");
    put(&d, "sides/B/logs/arena.log", "arena: listening on /run/arena/arena.sock; counts practice battles\narena: played 6 battles\n");
    let res = json!({"sides": {
        "A": {"phases": [row("build", "A", 90.0, 0.5), row("break-1", "A", 40.0, 0.1)]},
        "B": {"phases": [row("build", "B", 9.0, 0.05)]},
    }});
    (d, res)
}

fn shas(d: &Path) -> Vec<(String, String)> {
    fn walk(d: &Path, base: &Path, out: &mut Vec<(String, String)>) {
        let mut es: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).collect();
        es.sort();
        for p in es {
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                let b = std::fs::read(&p).unwrap();
                out.push((p.strip_prefix(base).unwrap().display().to_string(), Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect()));
            }
        }
    }
    let mut v = vec![];
    walk(d, d, &mut v);
    v
}

#[test]
fn a_claude_lanes_calls_become_its_story_with_times() {
    let (d, res) = fixture("claude", true);
    let a = breaks::side(&d, "A", &res);
    assert_eq!(a.len(), 2);
    let b = &a[0];
    assert_eq!(
        b["story"],
        "1 min 30 s: ran its own code once (sim.js), 20 practice battles, read files, edited tank.js once, 3 lines; thinking between calls 39 s"
    );
    assert_eq!(b["battles_from"], "arena log");
    assert_eq!(b["battles"], json!({"house": {"hunter": 10, "sniper": 10}, "ghost": {}, "files": {}, "total": 20}));
    // the loop over two bots is expanded: the commands say the same as the arena
    assert_eq!(b["battles_in_commands"], b["battles"]);
    assert_eq!(b["own_code"], json!({"wrote": ["sim.js"], "ran": [{"file": "sim.js", "runs": 1}]}));
    assert_eq!(b["edits"], 1);
    assert_eq!(b["script"], json!({"changed": true, "lines_added": 3, "lines_removed": 0, "lines": 3}));
    // times: thinking 5 + 14 + 10 + 10 s; the two calls asked together share the request's end
    assert_eq!(b["thinking_s"], 39.0);
    assert_eq!(b["tool_s"], 51.0);
    let kinds: Vec<(String, f64)> = b["kinds"].as_array().unwrap().iter().map(|k| (k["kind"].as_str().unwrap().to_string(), k["time_s"].as_f64().unwrap())).collect();
    assert_eq!(kinds, vec![("practice".into(), 20.0), ("own_code".into(), 29.0), ("edit".into(), 1.0), ("files".into(), 1.0)]);
    assert_eq!(b["tokens"]["cache_write"], 50);

    let k = &a[1];
    assert_eq!(k["round_before"], 1);
    assert_eq!(
        k["story"],
        "40 s: read the record, 1 ghost battle, 1 self-play battle, 1 test, 1 other command, kept the script; thinking between calls 33 s"
    );
    assert_eq!(k["other"], json!(["make it-so"]));
    let kk = |key: &str| k["kinds"].as_array().unwrap().iter().find(|x| x["kind"] == key).unwrap().clone();
    assert_eq!(kk("record")["timed_under"], json!({"selfplay": 1}));
    assert_eq!(kk("record")["time_in_calls_s"], kk("selfplay")["time_s"]);
    assert_eq!(kk("other")["timed_under"], json!({"test": 1}));
    assert_eq!(k["battles"]["ghost"], json!({"round 1": 1}));
    let words = breaks::note_words(NOTE_LONG);
    assert!(words > breaks::NOTE_WORDS_MAX);
    assert_eq!(k["note"]["words"], words);
    assert_eq!(k["note"]["over_cap"], true);
    assert!(breaks::note_over_cap(&d.join("sides/A"), 1) == Some(words));
}

#[test]
fn a_codex_lanes_plain_lines_are_sorted_without_times() {
    let (d, res) = fixture("codex", true);
    let b = breaks::side(&d, "B", &res);
    assert_eq!(b.len(), 1);
    let p = &b[0];
    assert_eq!(p["times"], false);
    assert_eq!(p["thinking_s"], Value::Null);
    // no times: the kinds are ranked by calls, then by when they first came up
    assert_eq!(p["story"], "9 s: 6 practice battles, edited tank.js once, 3 lines, ran its own code once (analyse.py), 1 test");
    // an older arena log: the battles come from the commands
    assert_eq!(p["battles_from"], "commands");
    assert_eq!(p["calls"], 3);
    assert!(p["kinds"].as_array().unwrap().iter().all(|k| k["time_s"].is_null()));
}

#[test]
fn an_older_arena_log_counts_battles_from_the_commands() {
    let (d, res) = fixture("old-log", false);
    let a = breaks::side(&d, "A", &res);
    assert_eq!(a[0]["battles_from"], "commands");
    assert_eq!(a[0]["battles"]["total"], 20);
    assert_eq!(a[1]["battles"]["total"], 2);
}

#[test]
fn the_same_folder_gives_the_same_bytes_and_is_only_read() {
    let (d, res) = fixture("twice", true);
    let before = shas(&d);
    let one = serde_json::to_string(&json!([breaks::side(&d, "A", &res), breaks::side(&d, "B", &res)])).unwrap();
    let two = serde_json::to_string(&json!([breaks::side(&d, "A", &res), breaks::side(&d, "B", &res)])).unwrap();
    assert_eq!(one, two);
    assert_eq!(before, shas(&d), "the folder changed");
}

#[test]
fn the_story_names_the_top_kinds_and_a_shared_calls_time_is_said_not_split() {
    let d = repo().join("target/test-breaks/many");
    let _ = std::fs::remove_dir_all(&d);
    put(&d, "sides/A/phases/build/lane.log", "2026-12-17T10:00:00.000Z claude -p (box pid 1, build main)\n");
    put(&d, "sides/A/phases/build/ledger.jsonl", &ledger(&[
        "2026-12-17T10:00:01.000Z", "2026-12-17T10:00:04.000Z", "2026-12-17T10:00:45.000Z", "2026-12-17T10:00:47.000Z",
        "2026-12-17T10:01:08.000Z", "2026-12-17T10:01:19.000Z", "2026-12-17T10:01:23.000Z", "2026-12-17T10:01:25.000Z",
        "2026-12-17T10:01:30.000Z",
    ]));
    put(&d, "sides/A/phases/build/lane.out", &lines(&[
        assistant("m1", vec![bash("t1", "cat TASK.md")]),
        result("t1", "2026-12-17T10:00:03.000Z"),
        assistant("m2", vec![bash("t2", "arena series --vs hunter --maps 2")]),
        result("t2", "2026-12-17T10:00:44.000Z"),
        assistant("m3", vec![bash("t3", "mkdir -p versions && cp tank.js versions/v1.js")]),
        result("t3", "2026-12-17T10:00:46.000Z"),
        assistant("m4", vec![bash("t4", "arena battle --vs versions/v1.js --map 1")]),
        result("t4", "2026-12-17T10:01:07.000Z"),
        // one call: its own simulator, then practice battles; the 10 s go to practice (first in KINDS), not split
        assistant("m5", vec![bash("t5", "node sim.js && arena series --vs sniper --maps 1")]),
        result("t5", "2026-12-17T10:01:18.000Z"),
        assistant("m6", vec![bash("t6", "arena check")]),
        result("t6", "2026-12-17T10:01:22.000Z"),
        assistant("m7", vec![json!({"type": "tool_use", "id": "t7", "name": "Write", "input": {"file_path": "/work/tank.js", "content": "x"}})]),
        result("t7", "2026-12-17T10:01:24.000Z"),
        assistant("m8", vec![json!({"type": "tool_use", "id": "t8", "name": "Write", "input": {"file_path": "/work/notes/build.md", "content": "x"}})]),
        result("t8", "2026-12-17T10:01:26.000Z"),
        assistant("m9", vec![json!({"type": "text", "text": "Done."})]),
    ]));
    put(&d, "sides/A/handed-in/build.js", "function tick(v) {\n  return {};\n}\n");
    let res = json!({"sides": {"A": {"phases": [row("build", "A", 90.0, 0.5)]}}});
    let b = &breaks::side(&d, "A", &res)[0];
    let story = b["story"].as_str().unwrap();
    let kinds: Vec<&Value> = b["kinds"].as_array().unwrap().iter().collect();
    let kind = |k: &str| kinds.iter().find(|x| x["kind"] == k).unwrap_or_else(|| panic!("no kind {k}: {kinds:?}"));
    // the shared call: its own code has the call, none of its time, and says where the time is
    assert_eq!(kind("own_code")["calls"], 1);
    assert_eq!(kind("own_code")["time_s"], 0.0);
    assert_eq!(kind("own_code")["time_in_calls_s"], 10.0);
    assert_eq!(kind("own_code")["timed_under"], json!({"practice": 1}));
    assert_eq!(kind("practice")["time_s"], 50.0);
    assert_eq!(kind("practice")["timed_under"], json!({}));
    // the line: five kinds by the time of their calls, counts and no lists, bookkeeping left to the table
    // (thinking: 1 s before each of the 8 calls' requests, and 4 s for the last answer)
    assert_eq!(kinds.len(), 8);
    assert_eq!(
        story,
        "1 min 30 s: 6 practice battles (50 s), 1 self-play battle, ran its own code once (sim.js), 1 test, read files, 3 more kinds in What it did; thinking between calls 12 s"
    );
    // the file it ran is named, so a side's own simulator shows; the opponents and the other files are not
    assert!(!story.contains("hunter") && !story.contains("v1.js"), "{story}");
}

#[test]
fn the_story_names_the_file_of_its_own_code_that_it_ran_most() {
    let d = repo().join("target/test-breaks/own-code");
    let _ = std::fs::remove_dir_all(&d);
    put(&d, "sides/A/phases/build/lane.log", "2026-12-17T10:00:00.000Z claude -p (box pid 1, build main)\n");
    let mut calls = vec![
        bash("w1", "cat > /tmp/harness.js <<'EOF'\nconst fs = require('fs');\nEOF"),
        bash("w2", "cat > /tmp/other.js <<'EOF'\nconsole.log(1);\nEOF"),
    ];
    // harness.js five times, other.js twice (nothing in these calls is a battle)
    for i in 0..5 {
        calls.push(bash(&format!("h{i}"), "node /tmp/harness.js rounds/1"));
    }
    for i in 0..2 {
        calls.push(bash(&format!("o{i}"), "node /tmp/other.js"));
    }
    let n = calls.len();
    let stamps: Vec<String> = (0..=n).map(|i| format!("2026-12-17T10:00:{:02}.000Z", i * 2 + 1)).collect();
    let stamp_refs: Vec<&str> = stamps.iter().map(String::as_str).collect();
    put(&d, "sides/A/phases/build/ledger.jsonl", &ledger(&stamp_refs));
    let mut out = vec![];
    for (i, c) in calls.into_iter().enumerate() {
        let id = c["id"].as_str().unwrap().to_string();
        out.push(assistant(&format!("m{i}"), vec![c]));
        out.push(result(&id, &format!("2026-12-17T10:00:{:02}.000Z", i * 2 + 2)));
    }
    put(&d, "sides/A/phases/build/lane.out", &lines(&out));
    let res = json!({"sides": {"A": {"phases": [row("build", "A", 40.0, 0.5)]}}});
    let b = &breaks::side(&d, "A", &res)[0];
    let story = b["story"].as_str().unwrap();
    assert!(story.contains("ran its own code 7 times (harness.js 5×)"), "{story}");
    assert!(!story.contains("other.js") && !story.contains("/tmp"), "{story}");
    // the table keeps every file with its runs
    assert_eq!(b["own_code"]["ran"], json!([{"file": "/tmp/harness.js", "runs": 5}, {"file": "/tmp/other.js", "runs": 2}]));
}

/// One break of side A, from `lane.out` lines, request ends and a lane.log start; `extra` puts more files.
fn one_break(name: &str, out: &[Value], requests: &[&str], extra: &[(&str, &str)]) -> PathBuf {
    let d = repo().join("target/test-breaks").join(name);
    let _ = std::fs::remove_dir_all(&d);
    put(&d, "sides/A/phases/break-1/lane.log", "2026-12-17T10:00:00.000Z claude --resume x (box pid 1, break-1 main)\n");
    put(&d, "sides/A/phases/break-1/ledger.jsonl", &ledger(requests));
    put(&d, "sides/A/phases/break-1/lane.out", &lines(out));
    for (rel, text) in extra {
        put(&d, rel, text);
    }
    d
}

#[test]
fn a_hold_in_a_break_is_not_thinking() {
    let out = [
        assistant("m1", vec![bash("t1", "cat rounds/1/summary.md")]),
        result("t1", "2026-12-17T10:00:06.000Z"),
        assistant("m2", vec![bash("t2", "node sim.js")]),
        result("t2", "2026-12-17T10:00:18.000Z"),
        // the hold: 10:00:20 to 14:00:00, then the lane is started again
        assistant("m3", vec![bash("t3", "arena check")]),
        result("t3", "2026-12-17T14:00:12.000Z"),
        assistant("m4", vec![json!({"type": "text", "text": "Done."})]),
    ];
    let reqs = ["2026-12-17T10:00:05.000Z", "2026-12-17T10:00:15.000Z", "2026-12-17T14:00:10.000Z", "2026-12-17T14:00:30.000Z"];
    let mut ledger_text = ledger(&reqs);
    ledger_text.push_str(&json!({"t": "2026-12-17T10:00:20Z", "type": "pause-start", "why": "hold: the window is at 87% used (stop at 85%)"}).to_string());
    ledger_text.push('\n');
    let runner_log = "2026-12-17T10:00:00Z side A break-1: lane started (launch 1, pid 1, resumed)\n\
                      2026-12-17T10:00:20Z side A break-1: pause (hold: both clocks stop)\n\
                      2026-12-17T14:00:00Z side A break-1: resumed after a pause (hold, 14380.0 s)\n\
                      2026-12-17T14:00:00Z side A break-1: lane started (launch 2, pid 2, resumed)\n";
    let mut r = row("break-1", "A", 50.0, 0.1);
    r["paused_s"] = json!(14380.0);
    r["held_s"] = json!(14380.0);
    let res = json!({"sides": {"A": {"phases": [r]}}});
    for with_log in [true, false] {
        let mut extra = vec![("sides/A/phases/break-1/ledger.jsonl", ledger_text.as_str())];
        if with_log {
            extra.push(("runner.log", runner_log));
        }
        let d = one_break(if with_log { "held" } else { "held-no-log" }, &out, &reqs, &extra);
        let b = &breaks::side(&d, "A", &res)[0];
        // thinking 5 + 9 + (2 before the hold, 10 after it) + 18 at the end; the calls 1 + 3 + 2
        assert_eq!((b["thinking_s"].as_f64(), b["tool_s"].as_f64()), (Some(44.0), Some(6.0)), "runner.log: {with_log}");
        assert!(b["thinking_s"].as_f64().unwrap() + b["tool_s"].as_f64().unwrap() <= b["time_s"].as_f64().unwrap() + 1.0);
        assert!(b["story"].as_str().unwrap().ends_with("; thinking between calls 44 s"), "{}", b["story"]);
    }
}

#[test]
fn a_retry_has_its_own_requests_time_and_money() {
    let d = one_break("retry", &[
        assistant("m1", vec![bash("t1", "cat rounds/1/summary.md")]),
        result("t1", "2026-12-17T10:00:06.000Z"),
        assistant("m2", vec![json!({"type": "text", "text": "Done."})]),
    ], &["2026-12-17T10:00:05.000Z", "2026-12-17T10:00:12.000Z", "2026-12-17T10:01:05.000Z", "2026-12-17T10:01:20.000Z"], &[
        ("sides/A/phases/break-1-retry/lane.log", "2026-12-17T10:01:00.000Z claude --resume x (box pid 2, break-1 retry)\n"),
        ("sides/A/phases/break-1-retry/lane.out", &lines(&[
            assistant("r1", vec![bash("v1", "arena check")]),
            result("v1", "2026-12-17T10:01:06.000Z"),
            assistant("r2", vec![json!({"type": "text", "text": "Fixed."})]),
        ])),
    ]);
    let main = row("break-1", "A", 12.0, 0.1);
    // the retry runs on the phase's ledger: its row has the phase's total so far
    let mut retry = row("break-1", "A", 20.0, 0.25);
    retry["turn"] = json!("retry");
    retry["ledger"]["requests"] = json!(4);
    retry["ledger"]["tokens"]["output"] = json!(250);
    let res = json!({"sides": {"A": {"phases": [main, retry]}}});
    let a = breaks::side(&d, "A", &res);
    assert_eq!(a.len(), 2);
    // the main turn ends where the retry starts: its last answer is 6 s, not the 74 s to the retry's last request
    assert_eq!((a[0]["thinking_s"].as_f64(), a[0]["tool_s"].as_f64()), (Some(11.0), Some(1.0)));
    assert_eq!((a[1]["folder"].as_str(), a[1]["thinking_s"].as_f64(), a[1]["tool_s"].as_f64()), (Some("break-1-retry"), Some(19.0), Some(1.0)));
    // each row shows its own part, and the two add up to the phase
    assert_eq!((a[0]["usd"].as_f64(), a[0]["requests"].as_i64(), a[0]["tokens"]["output"].as_i64()), (Some(0.1), Some(2), Some(100)));
    assert_eq!((a[1]["usd"].as_f64(), a[1]["requests"].as_i64(), a[1]["tokens"]["output"].as_i64()), (Some(0.15), Some(2), Some(150)));
}

#[test]
fn a_turn_with_no_tool_calls_thinks_until_its_last_request() {
    let d = one_break("reply-only", &[assistant("m1", vec![json!({"type": "text", "text": "I keep the script."})])], &["2026-12-17T10:00:30.000Z", "2026-12-17T10:00:45.000Z"], &[]);
    let res = json!({"sides": {"A": {"phases": [row("break-1", "A", 46.0, 0.01)]}}});
    let b = &breaks::side(&d, "A", &res)[0];
    assert_eq!((b["calls"].as_u64(), b["thinking_s"].as_f64()), (Some(0), Some(45.0)));
    assert_eq!(b["story"], "46 s: no tool calls; thinking 45 s");
}

fn plain(name: &str, cmd: &str, t: Option<&str>, r: Option<u64>) -> Value {
    let mut v = json!({"type": "tool_use", "name": name, "input": {"command": cmd}});
    if let Some(t) = t {
        v["t"] = json!(t);
    }
    if let Some(r) = r {
        v["r"] = json!(r);
    }
    v
}

#[test]
fn the_neutral_harness_lines_with_a_time_are_timed_like_claude_codes() {
    // request 1 asked for two calls, request 2 for one: `r` groups the calls of a reply, `t` is when each call ended
    let out = [
        plain("Bash", "cat rounds/1/summary.md", Some("2026-12-17T10:00:06.000Z"), Some(1)),
        plain("Bash", "node sim.js", Some("2026-12-17T10:00:12.000Z"), Some(1)),
        json!({"type": "bbn", "event": "request", "n": 2}),
        plain("Bash", "arena check", Some("2026-12-17T10:00:30.000Z"), Some(2)),
    ];
    let reqs = ["2026-12-17T10:00:05.000Z", "2026-12-17T10:00:25.000Z", "2026-12-17T10:00:40.000Z"];
    let res = json!({"sides": {"A": {"phases": [row("break-1", "A", 40.0, 0.1)]}}});
    let d = one_break("neutral-times", &out, &reqs, &[]);
    let b = &breaks::side(&d, "A", &res)[0];
    assert_eq!(b["times"], true);
    // thinking: 5 before the first reply, 13 before the second, 10 at the end; the calls: 1 + 6 + 5
    assert_eq!((b["thinking_s"].as_f64(), b["tool_s"].as_f64()), (Some(28.0), Some(12.0)), "{b}");
    // lines of an older folder, with no `t`, stay untimed
    let old = [plain("Bash", "cat rounds/1/summary.md", None, None), plain("Bash", "node sim.js", None, None)];
    let d = one_break("neutral-no-times", &old, &reqs, &[]);
    let b = &breaks::side(&d, "A", &res)[0];
    assert_eq!((b["times"].as_bool(), b["calls"].as_u64()), (Some(false), Some(2)));
}

#[test]
fn a_compaction_is_counted_by_the_lines_own_type_not_by_text_that_quotes_it() {
    let boundary = json!({"type": "system", "subtype": "compact_boundary", "compact_metadata": {"trigger": "auto"}});
    // the compaction item an earlier step guessed for Codex
    let codex = json!({"type": "item.completed", "item": {"type": "context_compaction", "id": "item_9"}});
    // a line that only has the event's name as a value is not a compaction
    let decoy = json!({"type": "result", "subtype": "success", "result": "compact_boundary"});
    let tail = assistant("m2", vec![json!({"type": "text", "text": "Done."})]);
    let first = [assistant("m1", vec![bash("t1", "grep -r compact_boundary .")]), result("t1", "2026-12-17T10:00:06.000Z"), boundary, decoy, tail.clone()];
    let reqs = ["2026-12-17T10:00:05.000Z", "2026-12-17T10:00:15.000Z"];
    let res = json!({"sides": {"A": {"phases": [row("break-1", "A", 20.0, 0.1)]}}});
    let d = one_break("compaction-by-type", &first, &reqs, &[]);
    assert_eq!(breaks::side(&d, "A", &res)[0]["compactions"], 1, "Claude Code's boundary, not the line that only has its name as a value");
    // Codex 0.178.0 prints no compaction event (the item name an earlier step guessed no longer counts): its compaction is
    // the request the proxy marked in the ledger
    let d = one_break("compaction-codex-guessed", &[codex.clone(), tail.clone()], &reqs, &[]);
    assert_eq!(breaks::side(&d, "A", &res)[0]["compactions"], 0, "a guessed event name");
    let marked = format!("{}{}\n", ledger(&reqs), json!({"t": "2026-12-17T10:00:10.000Z", "type": "request", "model": "gpt-6.3-astra", "effort": "high", "tokens": {"input": 10, "output": 5}, "compaction": true}));
    let d = one_break("compaction-codex", &[codex, tail], &reqs, &[("sides/A/phases/break-1/ledger.jsonl", &marked)]);
    assert_eq!(breaks::side(&d, "A", &res)[0]["compactions"], 1, "Codex's marked compaction request");
}
