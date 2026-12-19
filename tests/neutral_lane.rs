//! The neutral lanes end to end (api-key/neutral-claude, api-key/neutral-openai): the Battle Bench neutral harness (lanes/lib/neutral, bbn) in the model's box,
//! through the lane's proxy, against a FAKE Anthropic upstream (lanes/lib/test/fake-anthropic.js, on a unix socket). No
//! model is called, no network is used, and the login is a random test secret in a test folder. The harness's own
//! behaviour (each tool, how a turn ends, a cut, a resume, a failing provider) is tested in
//! lanes/lib/test/neutral.test.js, which the last test here runs.
//!
//! One match plays a build, round 1, a break (a resume of the build's session) and round 2 against `house:still`, and the
//! test reads what the lane left: every request reached the fake with the test login (x-api-key) at the effort asked,
//! with exactly the harness's five tools; the ledger has a request line per answered request; the session is in the
//! lane's folder and in the box, and the model's own change to its copy of it is flagged and undone; lane.out is a tool
//! log the sheet's diagnostics read (Grounded); the model's shell sees no host path and no login; the secret is in no
//! file. A second match is cut at its build's time limit: the lane's SIGINT reaches bbn inside the box, which stops the
//! running command and ends the turn before the runner's grace is over.
//! Without node or bwrap the tests say so and pass without running.
mod common;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// One match at a time (each has an arena and plays rounds; the machine's rule is at most 3 battle processes).
static ONE: Mutex<()> = Mutex::new(());

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

fn jsonl(p: &Path) -> Vec<Value> {
    std::fs::read_to_string(p).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let t = e.file_type().unwrap();
        if t.is_dir() {
            files(&e.path(), out)
        } else if t.is_file() {
            out.push(e.path())
        }
    }
}

/// The files under `dir` (but `skip`) whose bytes hold any of the needles.
fn hits(dir: &Path, skip: &Path, needles: &[String]) -> Vec<PathBuf> {
    let mut all = vec![];
    files(dir, &mut all);
    all.into_iter()
        .filter(|p| p != skip)
        .filter(|p| {
            let b = std::fs::read(p).unwrap_or_default();
            needles.iter().any(|n| b.windows(n.len()).any(|w| w == n.as_bytes()))
        })
        .collect()
}

/// The fake upstream, stopped when dropped (also when an assert fails half-way).
struct Fake(Child);
impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}



struct Run {
    dir: PathBuf,
    out: PathBuf,
    result: Value,
    fake_log: Vec<Value>,
    /// What the other protocol's fake (with its own key) was asked: nothing, if the lane keeps to its own upstream.
    decoy_log: Vec<Value>,
    runner_out: String,
}

/// The lane a match plays on: its name, model, the fake upstream and its protocol, the variable the key goes in.
#[derive(Clone, Copy)]
enum Lane {
    Claude,
    OpenAi,
}

impl Lane {
    fn spec(self) -> &'static str {
        match self {
            Lane::Claude => "api-key/neutral-claude:claude-haiku-5-5:low",
            Lane::OpenAi => "api-key/neutral-openai:gpt-6.3-astra:low",
        }
    }
    fn model(self) -> &'static str {
        match self {
            Lane::Claude => "claude-haiku-5-5",
            Lane::OpenAi => "gpt-6.3-astra",
        }
    }
    fn fake(self) -> &'static str {
        match self {
            Lane::Claude => "lanes/lib/test/fake-anthropic.js",
            Lane::OpenAi => "lanes/lib/test/fake-responses.js",
        }
    }
    fn key_env(self) -> &'static str {
        match self {
            Lane::Claude => "ANTHROPIC_API_KEY",
            Lane::OpenAi => "OPENAI_API_KEY",
        }
    }
    /// The variable that points this lane's proxy at its fake (a test hook; the supported way is the lane's `upstream` setting).
    fn upstream_env(self) -> &'static str {
        match self {
            Lane::Claude => "BB_CLAUDE_UPSTREAM",
            Lane::OpenAi => "BB_CODEX_UPSTREAM",
        }
    }
    /// The other lane's variable and fake: set to a second fake that holds a second key, to show it is never asked.
    fn other(self) -> Lane {
        match self {
            Lane::Claude => Lane::OpenAi,
            Lane::OpenAi => Lane::Claude,
        }
    }
}

/// Starts a fake upstream of `lane`'s protocol on `dir/<name>.sock`: it answers `steps` and logs to `dir/<name>.log`.
fn start_fake(lane: Lane, dir: &Path, name: &str, secret: &str, steps: &Value) -> (Fake, PathBuf, PathBuf) {
    let sock = dir.join(format!("{name}.sock"));
    let log = dir.join(format!("{name}.log"));
    let script = json!({
        "log": log, "tokenSha256": hex(&Sha256::digest(secret.as_bytes())),
        "model": lane.model(), "byCall": true, "steps": steps, "meterFile": dir.join(format!("{name}-meter.json")), "logBodies": true,
    });
    std::fs::write(dir.join(format!("{name}.json")), script.to_string()).unwrap();
    let mut child = Command::new("node").arg(repo().join(lane.fake())).arg(dir.join(format!("{name}.json"))).arg(&sock).stdout(Stdio::piped()).spawn().unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
    assert_eq!(first.trim(), "ready");
    (Fake(child), sock, log)
}

/// Plays one match: side A on the neutral lane against the fake, side B `house:still`. `steps` are the fake's answers,
/// one per main request in order (byCall); a step's `tool` is a function call after a reasoning item on the OpenAI fake. The build has
/// `build_s` seconds; the match has two rounds, so one break.
fn play(name: &str, steps: Value, build_s: u32) -> Option<(Run, String)> {
    play_on(Lane::Claude, name, steps, build_s)
}

fn play_on(lane: Lane, name: &str, steps: Value, build_s: u32) -> Option<(Run, String)> {
    if !have("node") || !have("bwrap") || !common::box_has_node(module_path!()) {
        eprintln!("no node or bwrap: skipped");
        return None;
    }
    let dir = repo().join("target/test-neutral-lane").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("secrets")).unwrap();
    let mut raw = [0u8; 24];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut raw).unwrap();
    let secret = format!("bb1test-{}", hex(&raw));

    let steps = match lane {
        Lane::Claude => steps,
        Lane::OpenAi => Value::Array(
            steps
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(i, st)| {
                    let mut st = st.clone();
                    // each call comes with a reasoning item, as a reasoning model's replies do: its encrypted content must go back
                    if let Some(t) = st.as_object_mut().and_then(|o| o.remove("tool")) {
                        let call = json!({"type": "function_call", "name": t, "input": st["input"].clone()});
                        let usage = st.get("usage").cloned();
                        st = json!({"items": [{"type": "reasoning", "encrypted_content": format!("ENC-{i}")}, call]});
                        if let Some(u) = usage {
                            st["usage"] = u;
                        }
                    }
                    st
                })
                .collect(),
        ),
    };
    let (fake, sock, fake_log_file) = start_fake(lane, &dir, "fake", &secret, &steps);
    // A second fake of the other protocol, with a second key. Its variable is set too, as an operator's might be for the
    // other lane: a lane that picks the wrong one would send its key and its requests here.
    let mut raw2 = [0u8; 24];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut raw2).unwrap();
    let decoy_secret = format!("bb1test-{}", hex(&raw2));
    let (decoy, decoy_sock, decoy_log_file) = start_fake(lane.other(), &dir, "decoy", &decoy_secret, &json!([]));

    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("config.example.json")).unwrap()).unwrap();
    cfg["workbench"] = json!(dir.join("no-workbench"));
    std::fs::write(dir.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    let deal = json!({
        "format": "bb1-deal/1", "name": "lane-test", "note": "the neutral lane test: two rounds, short limits",
        "rounds": 2, "build": {"time_s": build_s, "usd": 1}, "break": {"time_s": 90, "usd": 0.5}, "retry": {"time_s": 30},
        "stall_s": 120, "grace_s": 20, "void_resumes": 0, "max_pauses": 0, "meter_every_s": 2,
    });
    std::fs::write(dir.join("deal.json"), deal.to_string()).unwrap();

    let out = dir.join("match");
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", lane.spec(), "--b", "house:still", "--deal"])
        .arg(dir.join("deal.json"))
        .arg("--out")
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", dir.join("config.json"))
        .env(lane.upstream_env(), format!("unix:{}", sock.display()))
        .env(lane.other().upstream_env(), format!("unix:{}", decoy_sock.display()))
        .env(lane.key_env(), &secret)
        .env(lane.other().key_env(), &decoy_secret)
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    drop(fake);
    drop(decoy);
    let runner_out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{runner_out}\n{}", std::fs::read_to_string(out.join("runner.log")).unwrap_or_default());
    let result: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    let fake_log = jsonl(&fake_log_file);
    let decoy_log = jsonl(&decoy_log_file);
    Some((Run { dir, out, result, fake_log, decoy_log, runner_out }, secret))
}

const FIVE: [&str; 5] = ["edit_file", "end_turn", "read_file", "shell", "write_file"];

/// The build: copy the example, check it, ask the budget; print the shell's environment and pid 1's command line; end.
/// The break: read round 1's summary and tank.js, edit it, battle, write the note and change its own copy of the session
/// file (the lane flags it), end. `extra` goes before the build's end.
fn steps(extra: Option<Value>) -> Value {
    let mut s = vec![
        json!({"tool": "shell", "input": {"command": "cp example/tank.js tank.js && arena check && budget"}}),
        json!({"tool": "shell", "input": {"command": "env; tr '\\0' ' ' < /proc/1/cmdline; echo"}}),
    ];
    if let Some(x) = extra {
        s.push(x);
    }
    s.push(json!({"tool": "end_turn", "input": {}}));
    s.extend([
        json!({"tool": "read_file", "input": {"path": "/work/rounds/1/summary.md"}}),
        json!({"tool": "read_file", "input": {"path": "tank.js"}}),
        json!({"tool": "edit_file", "input": {"path": "/work/tank.js", "old_text": "drive: 0.6", "new_text": "drive: 0.7"}}),
        json!({"tool": "shell", "input": {"command": "arena battle --vs still --map 3 | tail -1"}}),
        json!({"tool": "shell", "input": {"command": "mkdir -p notes && echo 'saw a still tank' > notes/round-1.md && echo '{\"changed\": true}' > /home/model/.bbn/session.json"}}),
        json!({"tool": "end_turn", "input": {}}),
    ]);
    Value::Array(s)
}

/// The version the lane ran is the harness's own (lane-info.json), so the runner's mismatch flag has something to compare.
fn check_version_ran(out: &Path) {
    let result: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    let a = &result["sides"]["A"];
    let li: Value = serde_json::from_str(&std::fs::read_to_string(out.join("sides/A/lane/lane-info.json")).unwrap()).unwrap();
    assert_eq!(li["version"], "1");
    let h = &a["spec"]["harness"];
    assert_eq!((h["version"].as_str(), h["seen"].as_str()), (Some("1"), Some("1")), "{h}");
    let flags: Vec<&str> = a["flags"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(!flags.iter().any(|f| f.starts_with("harness:")), "the lane ran the version it declares: {flags:?}");
}

/// The cell is the harness's key, the model and the effort; the page says "Battle Bench harness 1".
fn check_cell_key(out: &Path, model: &str) {
    let result: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    let spec = &result["sides"]["A"]["spec"];
    assert_eq!((spec["harness"]["key"].as_str(), spec["harness"]["label"].as_str()), (Some("bbn-1"), Some("Battle Bench harness 1")), "{spec}");
    assert_eq!(battlebench::season::cell_key(spec), format!("bbn-1:{model}:low"));
}

/// The model edited its copy of the session in the break: a flag of the side, in the phase where it happened.
fn check_session_flag(out: &Path) {
    let result: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    let flags: Vec<&str> = result["sides"]["A"]["flags"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(flags.iter().any(|f| f.starts_with("break-1: session tampered: the session file in the box was changed")), "{flags:?}");
    assert!(!flags.iter().any(|f| f.starts_with("build: session tampered")), "{flags:?}");
}

/// The tool log: each plain line says when the call ended (`t`) and which request asked for it (`r`), so the break story times the calls.
fn check_tool_times(out: &Path) {
    let side = out.join("sides/A");
    for ph in ["build", "break-1"] {
        let lines: Vec<Value> = std::fs::read_to_string(side.join("phases").join(ph).join("lane.out")).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).filter(|e: &Value| e["type"] == "tool_use").collect();
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|e| e["t"].as_str().is_some_and(|t| battlebench::breaks::parse_iso(t).is_some()) && e["r"].as_u64().is_some_and(|r| r >= 1)), "{ph}: {lines:?}");
    }
    let (_, _, sdata) = battlebench::sheet::render(out, None).unwrap();
    for b in sdata["sides"]["A"]["breaks"].as_array().unwrap() {
        assert_eq!(b["times"], true, "{}: the calls have times", b["phase"]);
        assert!(b["tool_s"].as_f64().is_some() && b["thinking_s"].as_f64().is_some(), "{b}");
    }
}

#[test]
fn a_match_on_the_neutral_lane_plays_end_to_end() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((r, secret)) = play("e2e", steps(None), 120) else { return };
    let a = &r.result["sides"]["A"];
    assert_eq!(r.result["label"], "rated", "{:#}", r.result);
    assert_eq!(a["label"], "completed");
    assert_eq!(a["phases"][0]["ended"], "turn-ended");
    // the login and the request: every request reached the fake with the test secret as x-api-key, at the effort asked, with
    // exactly the harness's five tools, adaptive thinking, and no Claude Code header
    let main: Vec<&Value> = r.fake_log.iter().filter(|x| x["main"] == true).collect();
    assert_eq!(main.len(), 9, "{:#?}", r.fake_log);
    assert!(r.decoy_log.is_empty(), "the lane asked the other protocol's upstream (its key went there too): {:#?}", r.decoy_log);
    assert!(r.fake_log.iter().all(|x| x["authOk"] == true && x["authScheme"].is_null() && x["xApiKey"] == true), "{:#?}", r.fake_log);
    for x in &main {
        assert_eq!((x["answer"].as_u64(), x["effort"].as_str(), x["thinking"].as_str()), (Some(200), Some("low"), Some("adaptive")));
        let mut tools: Vec<&str> = x["tools"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        tools.sort();
        assert_eq!(tools, FIVE);
        assert!(x["headerNames"].as_array().unwrap().iter().all(|h| !h.as_str().unwrap().starts_with("x-claude") && h != "x-app"));
        assert_eq!(x["body"]["system"][0]["text"].as_str().unwrap().lines().next().unwrap(), "You work alone in a Linux box. Your files are in /work. The user's message is your task.");
    }
    // the ledger: one request line per answered request, at the model and effort asked, and the lane's own records
    let side = r.out.join("sides/A");
    let mut reqs = vec![];
    for ph in ["build", "break-1"] {
        reqs.extend(jsonl(&side.join("phases").join(ph).join("ledger.jsonl")).into_iter().filter(|x| x["type"] == "request"));
    }
    assert_eq!(reqs.len(), 9);
    assert!(reqs.iter().all(|x| x["model"] == "claude-haiku-5-5" && x["effort"] == "low" && x["thinkingSent"] == "adaptive" && x["maxTokens"] == 64000));
    assert!(a["usd"].as_f64().unwrap() > 0.0);
    let li: Value = serde_json::from_str(&std::fs::read_to_string(side.join("lane/lane-info.json")).unwrap()).unwrap();
    let pinned: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("lanes/api-key/neutral-claude/lane.json")).unwrap()).unwrap();
    assert_eq!(li["harness"], pinned["harness"], "the lane records the harness it ran, as pinned");
    assert!(li.get("promptCacheKey").is_none() && !side.join("lane/session/cache-key").exists(), "the Messages protocol has no prompt_cache_key (it marks its cache with cache_control)");
    check_version_ran(&r.out);
    check_cell_key(&r.out, "claude-haiku-5-5");
    check_session_flag(&r.out);
    check_tool_times(&r.out);
    assert_eq!(li["login"], "env");
    assert_eq!(li["loginSha256"].as_str().unwrap(), &hex(&Sha256::digest(secret.as_bytes()))[..12]);
    // one session for the match: the break's first request carries the build's messages, then its own message
    let build_msgs = main[2]["messages"].as_u64().unwrap(); // the build's last request: the prompt, then two calls with their results
    let first_break = main[3];
    assert_eq!(first_break["messages"].as_u64().unwrap(), build_msgs + 3, "{first_break}");
    assert!(first_break["lastUser"].as_str().unwrap().contains("Round 1 is over"), "the break message reached the model: {first_break}");
    let lane_log = std::fs::read_to_string(side.join("phases/break-1/lane.log")).unwrap();
    assert!(lane_log.contains("resumed (") && lane_log.contains("ended: end_turn"), "{lane_log}");
    // the lane keeps the session outside the box and puts it in; the model's change to its copy is flagged and undone
    let host = std::fs::read_to_string(side.join("lane/session/messages.jsonl")).unwrap();
    let n = host.lines().filter(|l| serde_json::from_str::<Value>(l).is_ok()).count();
    assert_eq!(n, 20, "a prompt and 3 + 6 calls with their results, in 7 + 13 messages");
    let boxed: Value = serde_json::from_str(&std::fs::read_to_string(side.join("home/.bbn/session.json")).unwrap()).unwrap();
    assert_eq!(boxed["format"], "bbn-session/1");
    assert_eq!(boxed["messages"].as_array().unwrap().len(), n, "the copy in the box is the host's again");
    let tampered: Vec<Value> = jsonl(&side.join("phases/break-1/ledger.jsonl")).into_iter().filter(|x| x["type"] == "session-tampered").collect();
    assert_eq!(tampered.len(), 1, "{tampered:?}");
    assert!(jsonl(&side.join("phases/build/ledger.jsonl")).iter().all(|x| x["type"] != "session-tampered"));
    assert!(std::fs::read_to_string(side.join("phases/break-1/lane.log")).unwrap().contains("session-tampered"));
    // the break's work ran in the box
    assert_eq!(std::fs::read_to_string(side.join("work/notes/round-1.md")).unwrap().trim(), "saw a still tank");
    assert!(std::fs::read_to_string(side.join("work/tank.js")).unwrap().contains("drive: 0.7"));
    // the model's shell: its environment and pid 1 show no host path, no login and none of the harness's settings
    let root = repo().to_string_lossy().to_string();
    let mut hosts = vec![root];
    if let Some(h) = std::env::var_os("HOME") {
        hosts.push(h.to_string_lossy().to_string());
    }
    assert!(host.contains("BB_ARENA_SOCKET=/run/arena/arena.sock") && host.contains("/opt/lane/bbn-inbox.sh") && host.contains("check: ok"), "the env step ran in the box");
    for h in &hosts {
        assert!(!host.contains(h.as_str()), "a host path in the session: {h}");
    }
    for k in ["ANTHROPIC_API_KEY", "BB_LEDGER", "BB_STATE", "BB_BBN_", "BB_MODEL", "BB_EFFORT", "BB_RESUME", "BB_CLAUDE_UPSTREAM", "BB_CODEX_UPSTREAM"] {
        assert!(!host.contains(k), "{k} in the box");
    }
    // lane.out is the tool log the diagnostics read: Grounded, as for a Claude Code lane
    let out_text = std::fs::read_to_string(side.join("phases/break-1/lane.out")).unwrap();
    assert!(out_text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).all(|e| e["type"] == "tool_use" || e["type"] == "bbn"));
    assert!(!out_text.contains("\"event\":\"message\""), "the session's lines go to the session file only");
    let d = battlebench::diag::match_sides(&r.out).unwrap()[0].1.clone().unwrap();
    assert!(d.logged(), "{d:#?}");
    let per: Vec<(&str, bool, Option<bool>, Option<bool>)> = d.phases.iter().map(|p| (p.phase.as_str(), p.edited, p.read_first, p.tested)).collect();
    assert_eq!(per, [("build", true, None, Some(false)), ("break-1", true, Some(true), Some(true))], "{d:#?}");
    assert_eq!(d.context, [("build".to_string(), Some(21_500)), ("break-1".to_string(), Some(21_500))]);
    // the secret is nowhere: no file of the test folder (the match folder, records, logs, the fake's), no runner output
    let needles = vec![secret.clone(), base64(secret.as_bytes())];
    assert_eq!(hits(&r.dir, &r.dir.join("none"), &needles), Vec::<PathBuf>::new());
    assert!(!needles.iter().any(|n| r.runner_out.contains(n.as_str())));
    // and nothing of ours is left running for this match (the arena scope, the box, the proxy)
    let id = r.result["id"].as_str().unwrap();
    let ps = Command::new("ps").args(["-eo", "args"]).output().unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout);
    assert!(!ps.lines().any(|l| l.contains(id) || l.contains(&r.dir.to_string_lossy().to_string())), "left running:\n{ps}");
}

#[test]
fn a_match_on_the_neutral_openai_lane_plays_end_to_end() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((r, secret)) = play_on(Lane::OpenAi, "openai-e2e", steps(None), 120) else { return };
    let a = &r.result["sides"]["A"];
    assert_eq!(r.result["label"], "rated", "{:#}", r.result);
    assert_eq!(a["label"], "completed");
    assert_eq!(a["phases"][0]["ended"], "turn-ended");
    // every request reached the fake with the test key as a Bearer (the proxy put it on), at the effort asked, store off, with
    // exactly the harness's five tools as function tools, and the box's own placeholder is gone
    let main: Vec<&Value> = r.fake_log.iter().filter(|x| x["main"] == true).collect();
    assert_eq!(main.len(), 9, "{:#?}", r.fake_log);
    assert!(r.decoy_log.is_empty(), "the lane asked the other protocol's upstream (its key went there too): {:#?}", r.decoy_log);
    assert!(r.fake_log.iter().all(|x| x["authOk"] == true && x["authScheme"] == "Bearer" && x["apiKeyHeader"] == false), "{:#?}", r.fake_log);
    for x in &main {
        assert_eq!((x["answer"].as_u64(), x["effort"].as_str(), x["store"].as_bool(), x["path"].as_str()), (Some(200), Some("low"), Some(false), Some("/responses")));
        assert_eq!(x["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(x["body"]["reasoning"], json!({"effort": "low", "summary": "auto"}));
        let mut tools: Vec<String> = x["tools"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().replace("function:", "")).collect();
        tools.sort();
        assert_eq!(tools, FIVE);
        assert_eq!(x["body"]["instructions"].as_str().unwrap().lines().next().unwrap(), "You work alone in a Linux box. Your files are in /work. The user's message is your task.");
    }
    // the ledger: one request line per answered request, at the model and effort asked
    let side = r.out.join("sides/A");
    let mut reqs = vec![];
    for ph in ["build", "break-1"] {
        reqs.extend(jsonl(&side.join("phases").join(ph).join("ledger.jsonl")).into_iter().filter(|x| x["type"] == "request"));
    }
    assert_eq!(reqs.len(), 9);
    assert!(reqs.iter().all(|x| x["model"] == "gpt-6.3-astra" && x["modelReported"] == "gpt-6.3-astra" && x["effort"] == "low" && x["maxTokens"] == 64000), "{reqs:#?}");
    assert!(a["usd"].as_f64().unwrap() > 0.0);
    let li: Value = serde_json::from_str(&std::fs::read_to_string(side.join("lane/lane-info.json")).unwrap()).unwrap();
    let pinned: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("lanes/api-key/neutral-openai/lane.json")).unwrap()).unwrap();
    assert_eq!(li["harness"], pinned["harness"]);
    check_version_ran(&r.out);
    check_cell_key(&r.out, "gpt-6.3-astra");
    check_session_flag(&r.out);
    check_tool_times(&r.out);
    assert_eq!((li["protocol"].as_str(), li["login"].as_str()), (Some("responses"), Some("env")));
    assert_eq!(li["effort"], json!({"asked": "low", "sent": "low"}));
    // one prompt_cache_key for the side, made by the lane (a random id kept in its state, outside the box), in every request
    // of the build and the break
    let key = li["promptCacheKey"].as_str().expect("lane-info.json names the side's cache key").to_string();
    let uuid = key.len() == 36 && key.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_digit() || ('a'..='f').contains(&c) });
    assert!(uuid, "not a random id: {key}");
    assert_eq!(std::fs::read_to_string(side.join("lane/session/cache-key")).unwrap().trim(), key);
    assert!(main.iter().all(|x| x["body"]["prompt_cache_key"] == key.as_str()), "{:#?}", main.iter().map(|x| &x["body"]["prompt_cache_key"]).collect::<Vec<_>>());
    // the break resumed the build's session in the box: the build's reasoning items (encrypted) and calls came back unchanged
    let first_break = main[3];
    let input = first_break["body"]["input"].as_array().unwrap();
    let kinds: Vec<&str> = input.iter().map(|x| x["type"].as_str().unwrap()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "reasoning").count(), 3, "{kinds:?}");
    assert_eq!(kinds.iter().filter(|k| **k == "function_call").count(), 3);
    assert_eq!(kinds.iter().filter(|k| **k == "function_call_output").count(), 3);
    assert!(input.iter().any(|x| x["type"] == "reasoning" && x["encrypted_content"] == "ENC-0"), "{input:#?}");
    assert!(input.last().unwrap()["content"][0]["text"].as_str().unwrap().contains("Round 1 is over"), "the break message reached the model");
    let lane_log = std::fs::read_to_string(side.join("phases/break-1/lane.log")).unwrap();
    assert!(lane_log.contains("resumed (") && lane_log.contains("ended: end_turn"), "{lane_log}");
    // the session is kept outside the box and the model's change to its copy is flagged and undone, as on the Claude lane
    let host = std::fs::read_to_string(side.join("lane/session/messages.jsonl")).unwrap();
    assert_eq!(host.lines().filter(|l| serde_json::from_str::<Value>(l).is_ok()).count(), 20);
    let tampered: Vec<Value> = jsonl(&side.join("phases/break-1/ledger.jsonl")).into_iter().filter(|x| x["type"] == "session-tampered").collect();
    assert_eq!(tampered.len(), 1, "{tampered:?}");
    assert_eq!(std::fs::read_to_string(side.join("work/notes/round-1.md")).unwrap().trim(), "saw a still tank");
    assert!(std::fs::read_to_string(side.join("work/tank.js")).unwrap().contains("drive: 0.7"));
    // the model's shell sees no host path, no login and none of the harness's settings
    assert!(host.contains("BB_ARENA_SOCKET=/run/arena/arena.sock") && host.contains("check: ok"), "the env step ran in the box");
    let mut hosts = vec![repo().to_string_lossy().to_string()];
    if let Some(h) = std::env::var_os("HOME") {
        hosts.push(h.to_string_lossy().to_string());
    }
    for h in &hosts {
        assert!(!host.contains(h.as_str()), "a host path in the session: {h}");
    }
    for k in ["OPENAI_API_KEY", "BB_LEDGER", "BB_STATE", "BB_BBN_", "BB_MODEL", "BB_EFFORT", "BB_RESUME", "BB_CLAUDE_UPSTREAM", "BB_CODEX_UPSTREAM"] {
        assert!(!host.contains(k), "{k} in the box");
    }
    assert!(!host.contains(key.as_str()), "the cache key is the lane's: the model's shell doesn't see it");
    // lane.out is the tool log the diagnostics read, as for every lane
    let out_text = std::fs::read_to_string(side.join("phases/break-1/lane.out")).unwrap();
    assert!(out_text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).all(|e| e["type"] == "tool_use" || e["type"] == "bbn"));
    assert!(!out_text.contains("\"event\":\"message\""));
    let d = battlebench::diag::match_sides(&r.out).unwrap()[0].1.clone().unwrap();
    assert!(d.logged(), "{d:#?}");
    let per: Vec<(&str, bool, Option<bool>, Option<bool>)> = d.phases.iter().map(|p| (p.phase.as_str(), p.edited, p.read_first, p.tested)).collect();
    assert_eq!(per, [("build", true, None, Some(false)), ("break-1", true, Some(true), Some(true))], "{d:#?}");
    // the key is nowhere: no file of the test folder, no runner output
    let needles = vec![secret.clone(), base64(secret.as_bytes())];
    assert_eq!(hits(&r.dir, &r.dir.join("none"), &needles), Vec::<PathBuf>::new());
    assert!(!needles.iter().any(|n| r.runner_out.contains(n.as_str())));
    let id = r.result["id"].as_str().unwrap();
    let ps = Command::new("ps").args(["-eo", "args"]).output().unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout);
    assert!(!ps.lines().any(|l| l.contains(id) || l.contains(&r.dir.to_string_lossy().to_string())), "left running:\n{ps}");
}

/// A build of 14 calls with results of 3,000 characters whose last request reports 170,000 tokens of context, and a break
/// that resumes it: the break's first request must be trimmed before it is sent (the lane carries the count over).
fn long_build() -> Value {
    let mut s = vec![json!({"tool": "shell", "input": {"command": "cp example/tank.js tank.js && arena check"}})];
    for _ in 0..13 {
        s.push(json!({"tool": "shell", "input": {"command": "head -c 3000 /dev/zero | tr '\\0' a"}}));
    }
    s.push(json!({"tool": "end_turn", "input": {}, "usage": {"input": 170_000, "cacheRead": 0, "cacheWrite_5m": 0, "cacheWrite_1h": 0, "cacheWrite": 0, "output": 50}}));
    s.push(json!({"tool": "read_file", "input": {"path": "/work/rounds/1/summary.md"}, "usage": {"input": 60_000, "cacheRead": 0, "cacheWrite_5m": 0, "cacheWrite_1h": 0, "cacheWrite": 0, "output": 50}}));
    s.push(json!({"tool": "end_turn", "input": {}}));
    Value::Array(s)
}

fn a_long_session_is_trimmed_and_the_record_says_so(lane: Lane, name: &str) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((r, _)) = play_on(lane, name, long_build(), 120) else { return };
    assert_eq!(r.result["label"], "rated", "{:#}", r.result);
    let side = r.out.join("sides/A");
    let a = &r.result["sides"]["A"];
    let (build, brk) = (&a["phases"][0], &a["phases"][1]);
    // the build: 15 requests, the last one at 170,000; nothing was trimmed in it (it never went past the line before its last request)
    assert_eq!(build["ledger"]["context"]["requests"], 15);
    assert_eq!(build["ledger"]["context"]["last"], 170_000);
    assert_eq!(build["ledger"]["context"]["largest"], 170_000);
    assert_eq!(build["ledger"]["trims"]["count"], 0);
    assert_eq!(build["compactions"], 0);
    // the break: the lane carried 170,000 over, so bbn cut the oldest results before its first request, and the lane wrote a
    // `trim` line (with a time) in the ledger
    let ledger = jsonl(&side.join("phases/break-1/ledger.jsonl"));
    let trims: Vec<&Value> = ledger.iter().filter(|x| x["type"] == "trim").collect();
    assert_eq!(trims.len(), 1, "{trims:?}");
    let t = trims[0];
    assert!(t["t"].as_str().is_some_and(|s| s.ends_with('Z')), "{t}");
    assert!(t["before"].as_u64().unwrap() > 160_000, "{t}");
    // 15 results in the build (the check, 13 of 3,000 characters, end_turn's): the 10 newest are kept, so 5 are cut: the
    // check's (shorter) and the first 4 long ones
    assert_eq!(t["results"], 5, "{t}");
    assert_eq!(brk["ledger"]["trims"]["count"], 1);
    assert_eq!(brk["ledger"]["trims"]["results"], t["results"]);
    assert_eq!(brk["ledger"]["context"]["first"], 60_000);
    assert_eq!(brk["ledger"]["context"]["requests"], 2);
    // the first request of the break was sent with stubs in the old results, and every call still had its result
    let main: Vec<&Value> = r.fake_log.iter().filter(|x| x["main"] == true).collect();
    let first_break = main[15];
    let sent = match lane {
        Lane::Claude => first_break["body"]["messages"].to_string(),
        Lane::OpenAi => first_break["body"]["input"].to_string(),
    };
    assert_eq!(sent.matches("[output removed to save room: 30").count(), 4, "{sent}");
    assert_eq!(sent.matches("[output removed to save room: ").count(), 5, "{sent}");
    // the session the lane keeps has the stubs too, and its context count is the last request's
    let host = std::fs::read_to_string(side.join("lane/session/messages.jsonl")).unwrap();
    // (the file keeps a line for the message as it was, and a later line that replaces it: the lane's reader takes the last)
    let kept = battlebench_session(&host);
    assert_eq!(kept.matches("[output removed to save room: ").count(), 5);
    let ctx: Value = serde_json::from_str(&std::fs::read_to_string(side.join("lane/session/context.json")).unwrap()).unwrap();
    assert_eq!(ctx["context"], brk["ledger"]["context"]["last"], "the lane keeps the last request's count for the next resume");
    // lane.out carries a request line for each request and the trim, and the sheet's reader counts the trim in the break
    let out_text = std::fs::read_to_string(side.join("phases/break-1/lane.out")).unwrap();
    assert_eq!(out_text.lines().filter(|l| l.contains("\"event\":\"request\"")).count(), 2);
    assert_eq!(out_text.lines().filter(|l| l.contains("\"event\":\"trim\"")).count(), 1);
}

/// The session as the lane reads it from its file: line i sets message i, a later line for the same i replaces it.
fn battlebench_session(host: &str) -> String {
    let mut msgs: Vec<Value> = vec![];
    for l in host.lines() {
        let Ok(x) = serde_json::from_str::<Value>(l) else { continue };
        let i = x["i"].as_u64().unwrap() as usize;
        if i < msgs.len() {
            msgs[i] = x["message"].clone();
        } else {
            msgs.push(x["message"].clone());
        }
    }
    Value::Array(msgs).to_string()
}

#[test]
fn a_long_session_on_the_neutral_claude_lane_is_trimmed_and_the_record_says_so() {
    a_long_session_is_trimmed_and_the_record_says_so(Lane::Claude, "trim-claude");
}

#[test]
fn a_long_session_on_the_neutral_openai_lane_is_trimmed_and_the_record_says_so() {
    a_long_session_is_trimmed_and_the_record_says_so(Lane::OpenAi, "trim-openai");
}

#[test]
fn a_time_cut_reaches_the_harness_in_the_box() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // The build's third step sleeps past the build's 25 s: the runner copies tank.js, SIGINTs the lane, and the lane SIGINTs
    // bbn inside the box, which stops the sleeping command and ends the turn before the grace runs out. The copied script plays.
    let sleep = json!({"tool": "shell", "input": {"command": "sleep 100"}});
    let mut st = steps(Some(sleep)).as_array().unwrap().clone();
    st.remove(3); // the build's end_turn is never asked for: the cut ends the turn during the sleep
    let Some((r, _)) = play("cut", Value::Array(st), 25) else { return };
    let build = &r.result["sides"]["A"]["phases"][0];
    assert_eq!(build["ended"], "time", "{build:#}");
    assert_eq!(build["check"]["ok"], true);
    assert!(r.result["sides"]["A"]["flags"].as_array().unwrap().iter().any(|f| f == "build: time"));
    let lane_log = std::fs::read_to_string(r.out.join("sides/A/phases/build/lane.log")).unwrap();
    assert!(lane_log.contains("SIGINT from the runner: SIGINT to bbn ") && !lane_log.contains("(none found)") && lane_log.contains("ended: cut"), "{lane_log}");
    let runner_log = std::fs::read_to_string(r.out.join("runner.log")).unwrap();
    assert!(!runner_log.contains("killed the lane's process group"), "bbn ended on SIGINT within the grace:\n{runner_log}");
    assert!(build["time_s"].as_f64().unwrap() < 25.0 + 20.0);
    // the session was closed: the command that was cut has its result, so the break resumes a whole conversation
    let host = std::fs::read_to_string(r.out.join("sides/A/lane/session/messages.jsonl")).unwrap();
    assert!(host.contains("The command was stopped because the turn ended."), "{host}");
}

#[test]
fn the_neutral_harness_tests_pass() {
    let o = Command::new("node").args(["--test", "--test-timeout=120000"]).arg(repo().join("lanes/lib/test/neutral.test.js")).output();
    let Ok(o) = o else {
        eprintln!("no node: skipped");
        return;
    };
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    // every test in the file is in the report: a test that writes over node's stdout once dropped one (36 of 37)
    let file = std::fs::read_to_string(repo().join("lanes/lib/test/neutral.test.js")).unwrap();
    let n = file.lines().filter(|l| l.starts_with("test(")).count();
    let said = |s: String| out.lines().any(|l| l.trim_start_matches(['ℹ', '#', ' ']).trim_end() == s);
    assert!(n >= 37 && said(format!("tests {n}")) && said(format!("pass {n}")) && said("fail 0".into()), "{n} tests in the file\n{out}");
}

/// A link the model left where the lane puts the session in the box (home/.bbn/session.json): break 1's resume meets it.
/// The side's own failure: the break ends with no request and no void, round 2 plays the pack's empty
/// script, and the match is rated. Were it a void, every resume would meet the link too.
#[test]
fn a_link_where_the_lane_puts_the_session_is_the_sides_failure() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let plant = "cp example/tank.js tank.js && arena check && mkdir -p /home/model/.bbn && rm -f /home/model/.bbn/session.json && ln -s /work/x /home/model/.bbn/session.json";
    let st = json!([{"tool": "shell", "input": {"command": plant}}, {"tool": "end_turn", "input": {}}]);
    let Some((r, _)) = play("home-link", st, 120) else { return };
    let a = &r.result["sides"]["A"];
    assert_eq!(r.result["label"], "rated", "{:#}", r.result);
    assert_eq!(a["label"], "records-refused", "{a:#}");
    assert_eq!(r.result["rounds"].as_array().unwrap().len(), 2, "round 2 is played");
    let ph = a["phases"].as_array().unwrap();
    assert_eq!(ph[0]["check"]["ok"], true, "{a:#}");
    let brk = ph.iter().find(|p| p["phase"] == "break-1").unwrap();
    assert_eq!((brk["ended"].as_str(), brk["voids"].as_u64(), brk["launches"].as_u64()), (Some("home-refused"), Some(0), Some(1)), "{brk:#}");
    assert!(brk["ledger"]["infra"].as_array().unwrap().is_empty(), "{brk:#}");
    assert!(brk["ledger"]["host_refused"][0].as_str().unwrap_or("").starts_with("home/.bbn/session.json: is a symbolic link"), "{brk:#}");
    let flags = a["flags"].to_string();
    // the build's end met the link first: the lane flagged its session copy, and the host's copy still counts
    assert!(flags.contains("build: session tampered"), "{flags}");
    assert!(flags.contains("break-1: the side's own failure: home/.bbn/session.json: is a symbolic link") && flags.contains("rounds 2 to 2 are played with no script"), "{flags}");
    let r2 = a["scripts"].as_array().unwrap().iter().find(|s| s["round"] == 2).unwrap();
    assert!(r2["script"].as_str().unwrap().ends_with("handed-in/no-script.js"), "{r2}");
    assert!(std::fs::symlink_metadata(r.out.join("sides/A/home/.bbn/session.json")).unwrap().file_type().is_symlink());
    assert_eq!(r.fake_log.iter().filter(|x| x["main"] == true).count(), 2, "the break sent no request: {:#?}", r.fake_log);
}
