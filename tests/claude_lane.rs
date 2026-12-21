//! The Claude lanes end to end: the real Claude Code CLI in the model's box, through the lane's proxy, against a FAKE
//! Anthropic upstream (lanes/lib/test/fake-anthropic.js, on a unix socket). No model is called, no network is used, and
//! the login is a random test secret in a test folder. One match each (a build, round 1, a break, round 2, against
//! `house:still`): api-key/claude, and two plan/claude cases (a private lane, not in this copy: they skip here).
//! The api-key/claude build is cut at its time limit, so the lane's SIGINT to claude in the box runs too; its match
//! folder is deep in the file system, so the proxy's socket goes in a short temp folder. One more api-key match has no
//! socket path that fits, and its lane fails at once with the reason.
//!
//! Each asserts: every request reached the upstream with the test login (authOk) and the lane's own scheme, at the
//! effort asked, with exactly the lane's tools, and with no attribution reminder from the CLI (the side's settings turn
//! it off, so every model gets the same prompt); the ledger has one line per answered request; the transcript is in the
//! side's own CLAUDE_CONFIG_DIR, and the break resumed the build's session; the model's shell saw no host path; and the
//! secret (or its base64) is in no file of the test folder (the match folder, its records and logs, the fake's log)
//! and not in the runner's output.
//!
//! The CLI comes from BB_CLAUDE_CLI, else the settings' lanes["api-key/claude"].cli (a private lane's own setting is the
//! last fallback). Without a CLI, node or bwrap the tests say so and pass without running (the lane's pinned sha256 is
//! checked by the lane itself).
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

fn expand(s: &str) -> PathBuf {
    match (s.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => PathBuf::from(h).join(rest),
        _ if Path::new(s).is_absolute() => PathBuf::from(s),
        _ => repo().join(s),
    }
}

/// The Claude Code CLI to test with, or None (the test is skipped and says why).
fn cli() -> Option<PathBuf> {
    let from_settings = || -> Option<PathBuf> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("battlebench.local.json")).ok()?).ok()?;
        ["/lanes/api-key~1claude/cli", "/lanes/plan~1claude/cli"].iter().find_map(|k| v.pointer(k).and_then(Value::as_str)).map(expand)
    };
    let p = std::env::var_os("BB_CLAUDE_CLI").map(PathBuf::from).or_else(from_settings)?;
    p.is_file().then_some(p)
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

enum Login {
    PlanFile,
    PlanEnv,
    ApiKey,
}

struct Run {
    dir: PathBuf,
    out: PathBuf,
    result: Value,
    fake_log: Vec<Value>,
    runner_out: String,
}

/// What a case changes: the build's time limit, the rounds, and the plan hook (its settings, and the clock it reads).
/// With `next_night`, the hook's clock is a file: once the match is held, it moves to that time.
struct Case {
    /// The box's system: the workbench image when it is built (workbench/build.sh), else the host's /usr.
    image: bool,
    build_s: u32,
    rounds: u32,
    plan_hook: Option<Value>,
    now_ms: Option<i64>,
    next_night: Option<i64>,
    /// The match folder deep in the file system: the lane's folder (BB_STATE) is longer than a unix socket path.
    deep: bool,
    /// The system's temp folder (TMPDIR) too long for even the short socket folder.
    long_tmp: bool,
}

const PLAIN: Case = Case { image: false, build_s: 120, rounds: 2, plan_hook: None, now_ms: None, next_night: None, deep: false, long_tmp: false };

/// A folder name that puts the match folder deep in the file system.
const DEEP: &str = "a-match-folder-deep-in-the-file-system-so-its-lane-socket-path-is-long";

/// Plays one match: side A on the lane against the fake, side B `house:still`. `steps` are the fake's answers, one
/// per main request in order (byCall).
fn play(name: &str, login: Login, steps: Value, case: Case) -> Option<(Run, String)> {
    let Some(cli) = cli() else {
        eprintln!("no Claude Code CLI (BB_CLAUDE_CLI or lanes[\"api-key/claude\"].cli in battlebench.local.json): skipped");
        return None;
    };
    if !have("node") || !have("bwrap") || !common::box_has_node(module_path!()) {
        eprintln!("no node or bwrap: skipped");
        return None;
    }
    let lane = if matches!(login, Login::ApiKey) { "api-key/claude" } else { "plan/claude" };
    if !repo().join("lanes").join(lane).is_dir() || (case.plan_hook.is_some() && !repo().join("lanes/plan/hook").is_dir()) {
        eprintln!("lanes/{lane} is not in this copy (a private lane): skipped");
        return None;
    }
    let dir = repo().join("target/test-claude-lane").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("secrets")).unwrap();

    // a random test secret, in a 600 file (the file case) or the runner's environment (the env cases)
    let mut raw = [0u8; 24];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut raw).unwrap();
    let secret = format!("bb1test-{}", hex(&raw));
    let token_file = dir.join("secrets/token");
    {
        use std::os::unix::fs::OpenOptionsExt;
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&token_file).unwrap();
        writeln!(f, "{secret}").unwrap();
    }

    // the fake upstream
    let sock = dir.join("fake.sock");
    let script = json!({
        "log": dir.join("fake.log"), "tokenSha256": hex(&Sha256::digest(secret.as_bytes())),
        "model": "claude-haiku-5-5", "byCall": true, "steps": steps, "meterFile": dir.join("meter.json"),
    });
    std::fs::write(dir.join("meter.json"), json!({"weekly": 20}).to_string()).unwrap();
    std::fs::write(dir.join("script.json"), script.to_string()).unwrap();
    let mut child = Command::new("node").arg(repo().join("lanes/lib/test/fake-anthropic.js")).arg(dir.join("script.json")).arg(&sock).stdout(Stdio::piped()).spawn().unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
    assert_eq!(first.trim(), "ready");
    let fake = Fake(child);

    // the settings and a short deal: build, round 1, break 1, round 2
    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("config.example.json")).unwrap()).unwrap();
    for l in ["plan/claude", "api-key/claude"] {
        cfg["lanes"][l]["cli"] = json!(cli);
    }
    if matches!(login, Login::PlanFile) {
        cfg["lanes"]["plan/claude"]["token_file"] = json!(token_file);
    }
    if !case.image {
        cfg["workbench"] = json!(dir.join("no-workbench"));
    }
    if let Some(h) = &case.plan_hook {
        let mut h = h.clone();
        let t = repo().join("lanes/plan/hook/test");
        h["usageCommand"] = json!(["node", t.join("fake-meter.js"), dir.join("meter.json")]);
        h["quietCommand"] = json!(["node", t.join("fake-quiet.js"), dir.join("quiet.json")]);
        h["stateDir"] = json!(dir.join("plan-state"));
        cfg["plan_hook"] = h;
        cfg["hook"] = json!(repo().join("lanes/plan/hook/hook"));
    }
    std::fs::write(dir.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    let deal = json!({
        "format": "bb1-deal/1", "name": "lane-test", "note": "the Claude lane test: two rounds, short limits",
        "rounds": case.rounds, "build": {"time_s": case.build_s, "usd": 1}, "break": {"time_s": 90, "usd": 0.5}, "retry": {"time_s": 30},
        "stall_s": 120, "grace_s": 20, "void_resumes": 0, "max_pauses": 0, "meter_every_s": 2,
    });
    std::fs::write(dir.join("deal.json"), deal.to_string()).unwrap();

    let out = if case.deep { dir.join(DEEP).join("match") } else { dir.join("match") };
    if case.deep {
        let state = out.join("sides/A/lane");
        assert!(state.as_os_str().len() > 108, "BB_STATE is only {} bytes", state.as_os_str().len());
    }
    let mut c = Command::new("nice");
    if case.long_tmp {
        let tmp = dir.join("t".repeat(110));
        std::fs::create_dir_all(&tmp).unwrap();
        c.env("TMPDIR", tmp);
    }
    c.args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", &format!("{lane}:claude-haiku-5-5:low"), "--b", "house:still", "--deal"])
        .arg(dir.join("deal.json"))
        .arg("--out")
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", dir.join("config.json"))
        .env("BB_CLAUDE_UPSTREAM", format!("unix:{}", sock.display()))
        .env_remove("BB_HOOK")
        .env_remove("BB_CLAUDE_CLI")
        .env_remove("BB_CLAUDE_TOKEN_FILE")
        .env_remove("BB_CLAUDE_OAUTH_TOKEN")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("CLAUDE_CODE_OAUTH_TOKEN");
    if let Some(t) = case.now_ms {
        c.env("BB_HOOK_NOW_MS", t.to_string());
    }
    // the clock moves to the next night once the runner holds the match (its meter.jsonl has a hold answer)
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mover = case.next_night.map(|next| {
        let now_file = dir.join("now.txt");
        std::fs::write(&now_file, case.now_ms.unwrap().to_string()).unwrap();
        c.env("BB_HOOK_NOW_FILE", &now_file);
        let (meter, stop) = (out.join("meter.jsonl"), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if jsonl(&meter).iter().any(|m| m["answer"]["hold"].is_string()) {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    std::fs::write(&now_file, next.to_string()).unwrap();
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            false
        })
    });
    match login {
        Login::PlanFile => {}
        Login::PlanEnv => {
            c.env("BB_CLAUDE_OAUTH_TOKEN", &secret);
        }
        Login::ApiKey => {
            c.env("ANTHROPIC_API_KEY", &secret);
        }
    }
    let o = c.output().unwrap();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(m) = mover {
        assert!(m.join().unwrap(), "the match was never held");
    }
    drop(fake);
    let runner_out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{runner_out}\n{}", std::fs::read_to_string(out.join("runner.log")).unwrap_or_default());
    let result: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    let fake_log = jsonl(&dir.join("fake.log"));
    Some((Run { dir, out, result, fake_log, runner_out }, secret))
}

/// What every lane run must show.
fn common(r: &Run, secret: &str, scheme: &str, from: &str) {
    let a = &r.result["sides"]["A"];
    assert_eq!(r.result["label"], "rated", "{:#}", r.result);
    assert_eq!(a["label"], "completed");
    // the login: every request reached the fake with the test secret, in the lane's scheme
    let main: Vec<&Value> = r.fake_log.iter().filter(|x| x["main"] == true).collect();
    assert!(main.len() >= 4, "{:#?}", r.fake_log);
    no_attribution(r);
    assert!(r.fake_log.iter().all(|x| x["authOk"] == true), "a request without the test login: {:#?}", r.fake_log);
    for x in &main {
        assert_eq!(x["answer"], 200);
        assert_eq!(x["effort"], "low", "the effort asked reaches the provider");
        let mut tools: Vec<String> = x["tools"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect();
        tools.sort();
        assert_eq!(tools, ["Bash", "Edit", "Glob", "Grep", "Read", "Write"], "exactly the lane's tools");
        let beta: Vec<&str> = x["beta"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        match scheme {
            "bearer" => assert!(x["authScheme"] == "Bearer" && x["xApiKey"] == false && beta.iter().any(|b| b.starts_with("oauth-")), "{x}"),
            _ => assert!(x["authScheme"].is_null() && x["xApiKey"] == true && !beta.iter().any(|b| b.starts_with("oauth-")), "{x}"),
        }
    }
    // the ledger: one request line per answered main request, at the model and effort asked
    let side = r.out.join("sides/A");
    let mut reqs = vec![];
    for ph in ["build", "break-1"] {
        reqs.extend(jsonl(&side.join("phases").join(ph).join("ledger.jsonl")).into_iter().filter(|x| x["type"] == "request"));
    }
    assert_eq!(reqs.len(), r.fake_log.iter().filter(|x| x["answer"] == 200).count());
    assert!(reqs.iter().all(|x| x["model"] == "claude-haiku-5-5" && x["effort"] == "low"));
    assert!(a["usd"].as_f64().unwrap() > 0.0);
    // lane-info: the pinned CLI, where the login came from, and only a prefix of its hash
    let li: Value = serde_json::from_str(&std::fs::read_to_string(side.join("lane/lane-info.json")).unwrap()).unwrap();
    assert_eq!((li["version"].as_str(), li["login"].as_str()), (Some("2.1.354"), Some(from)));
    assert_eq!(li["loginSha256"].as_str().unwrap(), &hex(&Sha256::digest(secret.as_bytes()))[..12]);
    // one session for the match: the build's, resumed at the break, its transcript in the side's own config folder
    let sid = |ph: &str| -> String {
        let out = std::fs::read_to_string(side.join("phases").join(ph).join("lane.out")).unwrap();
        let init = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|e| e["type"] == "system" && e["subtype"] == "init").expect("an init line");
        init["session_id"].as_str().unwrap().to_string()
    };
    let s = sid("build");
    assert_eq!(sid("break-1"), s, "the break resumes the build's session");
    assert!(std::fs::read_to_string(side.join("phases/break-1/lane.log")).unwrap().contains(&format!("--resume {s}")));
    let tr = side.join("home/.claude/projects/-work").join(format!("{s}.jsonl"));
    assert!(tr.is_file(), "{}", tr.display());
    if let Some(h) = std::env::var_os("HOME") {
        let projects = PathBuf::from(h).join(".claude/projects");
        for d in std::fs::read_dir(&projects).into_iter().flatten().flatten() {
            assert!(!d.path().join(format!("{s}.jsonl")).exists(), "the transcript leaked into {}", d.path().display());
        }
    }
    // the break's message reached the model, and its tool ran in the box
    assert!(main.iter().any(|x| x["lastUser"].as_str().unwrap_or("").contains("Round 1 is over")), "the break message");
    assert_eq!(std::fs::read_to_string(side.join("work/notes/round-1.md")).unwrap().trim(), "saw a still tank");
    // the model's shell: its environment and pid 1 show no host path and no login
    let build_out = std::fs::read_to_string(side.join("phases/build/lane.out")).unwrap();
    assert!(build_out.contains("BB_ARENA_SOCKET=/run/arena/arena.sock") && build_out.contains("/opt/lane/inbox.sh"), "the env step ran");
    let root = repo().to_string_lossy().to_string();
    let mut host = vec![root.clone()];
    if let Some(h) = std::env::var_os("HOME") {
        host.push(h.to_string_lossy().to_string());
    }
    for out in ["build", "break-1"].map(|ph| std::fs::read_to_string(side.join("phases").join(ph).join("lane.out")).unwrap()) {
        for e in out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["type"] == "user") {
            let text = e["message"].to_string();
            for h in &host {
                assert!(!text.contains(h.as_str()), "a host path in a tool result: {text}");
            }
            for k in ["BB_CLAUDE_OAUTH_TOKEN", "BB_CLAUDE_TOKEN_FILE", "BB_LEDGER", "BB_STATE"] {
                assert!(!text.contains(k), "{k} in the box: {text}");
            }
        }
    }
    assert!(build_out.contains("check: ok"), "arena check ran in the box");
    // the secret is nowhere: no file of the test folder (the match folder, records, logs, the fake's), no runner output
    let needles = vec![secret.to_string(), base64(secret.as_bytes())];
    assert_eq!(hits(&r.dir, &r.dir.join("secrets/token"), &needles), Vec::<PathBuf>::new());
    assert!(!needles.iter().any(|n| r.runner_out.contains(n.as_str())));
    // the diagnostics read the CLI's own tool log (its stream-json in lane.out), and the gateway's ledger for the
    // context: every request of the fake carries 1,000 + 20,000 cached + 500 written input tokens
    let [_, (_, house)] = battlebench::diag::match_sides(&r.out).unwrap();
    assert!(house.is_none());
    let d = battlebench::diag::match_sides(&r.out).unwrap()[0].1.clone().unwrap();
    assert!(d.logged(), "{d:#?}");
    assert_eq!(d.context, [("build".to_string(), Some(21_500)), ("break-1".to_string(), Some(21_500))]);
    assert!(d.phases[0].edited, "the build's cp into tank.js is an edit");
    // and nothing of ours is left running for this match (the arena scope, the box, the proxy)
    let id = r.result["id"].as_str().unwrap();
    let ps = Command::new("ps").args(["-eo", "args"]).output().unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout);
    assert!(!ps.lines().any(|l| l.contains(id) || l.contains(&r.dir.to_string_lossy().to_string())), "left running:\n{ps}");
}

/// The CLI's own reminders in the model's messages: there are some (the environment, the date), but none about
/// attribution, which would name the model (the side's settings.json turns it off).
fn no_attribution(r: &Run) {
    let main: Vec<&Value> = r.fake_log.iter().filter(|x| x["main"] == true).collect();
    let first: Vec<&str> = main[0]["reminders"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(first.iter().any(|x| x.starts_with("# Environment")), "the first request's reminders: {first:?}");
    for x in &main {
        let rs = x["reminders"].to_string();
        assert!(!rs.contains("ttribution") && !rs.contains("Co-Authored"), "an attribution reminder: {rs}");
    }
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(r.out.join("sides/A/home/.claude/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["attribution"], json!({"commit": "", "pr": ""}));
}

/// The build: copy the example, check it, ask the budget; then print the shell's environment and pid 1's command line.
/// The break: write the note, then end the turn.
fn steps(build_extra: Option<Value>) -> Value {
    let mut s = vec![
        json!({"tool": "Bash", "input": {"command": "cp example/tank.js tank.js && arena check && budget"}}),
        json!({"tool": "Bash", "input": {"command": "env; tr '\\0' ' ' < /proc/1/cmdline; echo"}}),
    ];
    if let Some(x) = build_extra {
        s.push(x);
    }
    s.push(json!({"text": "Done: tank.js is the example."}));
    s.push(json!({"tool": "Bash", "input": {"command": "mkdir -p notes && echo 'saw a still tank' > notes/round-1.md && budget"}}));
    s.push(json!({"text": "Done with the break."}));
    Value::Array(s)
}

#[test]
fn plan_lane_with_the_token_from_a_file() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // on the workbench image when it is built: the CLI, the bridge (node) and the model's tools run on it alone
    let Some((r, secret)) = play("plan-file", Login::PlanFile, steps(None), Case { image: true, ..PLAIN }) else { return };
    common(&r, &secret, "bearer", "file");
    let m: Value = serde_json::from_str(&std::fs::read_to_string(r.out.join("match.json")).unwrap()).unwrap();
    if repo().join("workbench/rootfs/usr/bin/bash").exists() {
        assert_ne!(m["versions"]["workbench"], "host /usr", "{m:#}");
        let out = std::fs::read_to_string(r.out.join("sides/A/phases/build/lane.out")).unwrap();
        assert!(!out.contains("LD_LIBRARY_PATH=/opt/claude-lib"), "the image has the CLI's libraries");
    } else {
        eprintln!("no workbench image (workbench/build.sh): the box ran on the host's /usr");
    }
    assert_eq!(r.result["sides"]["A"]["phases"][0]["ended"], "turn-ended");
}

#[test]
fn plan_lane_with_the_token_from_the_environment() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // Grounded on the CLI's own tool calls. The build copies the example and checks it, with no battle after. The
    // break first tries an Edit of tank.js whose text isn't there (the CLI answers with an error: not an edit), reads
    // round 1's record, reads and edits tank.js with the Edit tool, then battles, then writes its note.
    let mut st = steps(None).as_array().unwrap().clone();
    let note = st.remove(3);
    let edit = json!({"tool": "Edit", "input": {"file_path": "/work/tank.js", "old_string": "drive: 0.6", "new_string": "drive: 0.7"}});
    st.splice(
        3..3,
        [
            json!({"tool": "Edit", "input": {"file_path": "/work/tank.js", "old_string": "no such text", "new_string": "x"}}),
            json!({"tool": "Read", "input": {"file_path": "/work/rounds/1/summary.md"}}),
            json!({"tool": "Read", "input": {"file_path": "/work/tank.js"}}),
            edit,
            json!({"tool": "Bash", "input": {"command": "arena battle --vs still --map 3 | tail -1"}}),
            note,
        ],
    );
    let Some((r, secret)) = play("plan-env", Login::PlanEnv, Value::Array(st), PLAIN) else { return };
    common(&r, &secret, "bearer", "env");
    let side = r.out.join("sides/A");
    let brk = std::fs::read_to_string(side.join("phases/break-1/lane.out")).unwrap();
    let results: Vec<Value> = brk.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["type"] == "user").flat_map(|e| e["message"]["content"].as_array().cloned().unwrap_or_default()).filter(|b| b["type"] == "tool_result").collect();
    assert_eq!(results.first().map(|b| b["is_error"] == true), Some(true), "the CLI refused the first edit: {results:#?}");
    assert!(std::fs::read_to_string(side.join("work/tank.js")).unwrap().contains("drive: 0.7"), "the second edit happened");
    let d = battlebench::diag::match_sides(&r.out).unwrap()[0].1.clone().unwrap();
    let per: Vec<(&str, bool, Option<bool>, Option<bool>)> = d.phases.iter().map(|p| (p.phase.as_str(), p.edited, p.read_first, p.tested)).collect();
    assert_eq!(per, [("build", true, None, Some(false)), ("break-1", true, Some(true), Some(true))], "{d:#?}");
    assert_eq!((d.read_first(), d.tested(), d.unseen), ([1, 1], [1, 2], 0));
    assert_eq!(d.changed, [2], "one line replaced: one removed, one added");
    // and the report says so, beside the rating
    let views = r.dir.join("views");
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "report"])
        .arg(&r.out)
        .args(["--gauntlet", "none", "--resamples", "50", "--out"])
        .arg(&views)
        .env("BB_CONFIG", r.dir.join("config.json"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let md = std::fs::read_to_string(views.join("season.md")).unwrap();
    let rows: Vec<&str> = md.lines().filter(|l| l.starts_with("| Haiku 5.5 · low ·")).collect();
    assert!(rows.iter().any(|l| l.contains("| 1 of 1 breaks | 1 of 2 phases |")), "{md}");
    assert!(rows.iter().any(|l| l.ends_with("| 2 | 22 k · 22 k |")), "{md}");
    // the variable went to the lane and its proxy only: the arena's process and the box never had it
    let lane_out = std::fs::read_to_string(r.out.join("sides/A/phases/build/lane.out")).unwrap();
    assert!(!lane_out.contains("BB_CLAUDE_OAUTH_TOKEN"));
}

#[test]
fn api_key_lane_and_a_time_cut() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // The build's third step sleeps past the build's 25 s: the runner copies tank.js, SIGINTs the lane, and the lane
    // SIGINTs claude inside the box, which ends the turn before the grace runs out. The copied script plays.
    let sleep = json!({"tool": "Bash", "input": {"command": "sleep 100"}});
    let mut st = steps(Some(sleep)).as_array().unwrap().clone();
    st.remove(3); // the build's closing text is never asked for: the cut ends the turn during the sleep
    // The match folder is deep: the lane's folder (BB_STATE) is longer than a unix socket path may be, so the proxy's
    // socket goes in a short temp folder, removed when the turn ends.
    let Some((r, secret)) = play("api-key", Login::ApiKey, Value::Array(st), Case { build_s: 25, deep: true, ..PLAIN }) else { return };
    common(&r, &secret, "x-api-key", "env");
    for ph in ["build", "break-1"] {
        let log = std::fs::read_to_string(r.out.join("sides/A/phases").join(ph).join("lane.log")).unwrap();
        let line = log.lines().find(|l| l.contains("the proxy's socket is in ")).unwrap_or_else(|| panic!("{ph}: no short socket folder: {log}"));
        let folder = line.split("the proxy's socket is in ").nth(1).unwrap().split(" (").next().unwrap();
        assert!(folder.len() + "/proxy.sock".len() <= 107, "{folder}");
        assert!(!Path::new(folder).exists(), "{ph}: {folder} is left after the turn");
    }
    let build = &r.result["sides"]["A"]["phases"][0];
    assert_eq!(build["ended"], "time", "{build:#}");
    assert_eq!(build["check"]["ok"], true);
    assert!(r.result["sides"]["A"]["flags"].as_array().unwrap().iter().any(|f| f == "build: time"));
    let lane_log = std::fs::read_to_string(r.out.join("sides/A/phases/build/lane.log")).unwrap();
    assert!(lane_log.contains("SIGINT from the runner: SIGINT to claude ") && !lane_log.contains("(none found)"), "{lane_log}");
    let runner_log = std::fs::read_to_string(r.out.join("runner.log")).unwrap();
    assert!(!runner_log.contains("killed the lane's process group"), "claude ended on SIGINT within the grace:\n{runner_log}");
    assert!(build["time_s"].as_f64().unwrap() < 25.0 + 20.0);
}

#[test]
fn plan_lane_under_the_plan_hook_is_held_at_the_nights_cap_and_goes_on_the_next_night() {
    // The plan lane's own hook (lanes/plan/hook) with a fake meter and a fake quiet check, its clock (a file) set to
    // 01:00 on a winter night: the precheck lets the match start (the night's base: 20% of the week). In the build the
    // model's second tool call moves the fake meter to 31%: at the next meter reading the night has used 11 points of
    // its 10. That cap is ours, not the model's (design 5.6): the hook answers hold, and the runner stops claude in the
    // box (SIGINT) with the clock stopped. The hook says wait while it is still that night; the test then moves the
    // clock to 01:00 the next night, the hook says go (a new night, base 31), and the build resumes its session and
    // ends its turn. No side is cut or flagged with a limit; the hold is flagged.
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let st = json!([
        {"tool": "Bash", "input": {"command": "cp example/tank.js tank.js && arena check && budget"}},
        {"tool": "Bash", "input": {"command": "sleep 100"}, "setMeter": {"weekly": 31}},
        {"text": "Done: tank.js is the example."},
    ]);
    // 2026-12-14 01:00 and 2026-12-15 01:00 in the defaults' time zone (America/New_York, EST: UTC-5)
    let now = 1_797_228_000_000i64; // 2026-12-14T06:00:00Z
    let next = now + 86_400_000;
    let case = Case { image: false, build_s: 120, rounds: 1, plan_hook: Some(json!({"waitRetryS": 1})), now_ms: Some(now), next_night: Some(next), deep: false, long_tmp: false };
    let Some((r, secret)) = play("plan-hook", Login::PlanFile, st, case) else { return };
    let side = r.out.join("sides/A");
    let build = &r.result["sides"]["A"]["phases"][0];
    assert_eq!((build["ended"].as_str(), build["check"]["ok"].as_bool(), build["launches"].as_u64()), (Some("turn-ended"), Some(true), Some(2)), "{build:#}");
    assert_eq!(build["limits_hit"], json!([]));
    assert!(build["held_s"].as_f64().unwrap() > 1.0, "{build:#}");
    assert_eq!(r.result["label"], "rated");
    let holds = r.result["holds"].as_array().unwrap();
    assert_eq!(holds.len(), 1, "{:#}", r.result);
    assert!(holds[0]["why"].as_str().unwrap().contains("reached 11 points of the week (cap 10)"), "{holds:?}");
    let flags = r.result["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("build: held ") && !flags.contains("build: cap"), "{flags}");
    // two nights, each with its own base; the hook waited, then let the match go on
    for (night, base) in [("2026-12-14", 20), ("2026-12-15", 31)] {
        let n: Value = serde_json::from_str(&std::fs::read_to_string(r.dir.join(format!("plan-state/night-{night}.json"))).unwrap()).unwrap();
        assert_eq!(n["base"], base, "{night}");
    }
    let meter = jsonl(&r.out.join("meter.jsonl"));
    let hold = meter.iter().find(|m| m["answer"]["hold"].is_string()).expect("a hold answer");
    assert!(hold["answer"]["hold"].as_str().unwrap().contains("reached 11 points of the week (cap 10)"), "{hold}");
    let asks: Vec<&Value> = meter.iter().filter(|m| m["event"] == "hold").collect();
    assert!(asks.len() >= 2 && asks[0]["answer"]["wait"].as_str().unwrap().contains("used 11 points"), "{asks:?}");
    assert_eq!(asks.last().unwrap()["answer"]["go"], true, "{asks:?}");
    // claude in the box was stopped by SIGINT, and the same session went on with the fixed message
    let lane_log = std::fs::read_to_string(side.join("phases/build/lane.log")).unwrap();
    assert!(lane_log.contains("SIGINT from the runner: SIGINT to claude ") && !lane_log.contains("(none found)"), "{lane_log}");
    assert!(lane_log.contains("--resume "), "{lane_log}");
    let resume = std::fs::read_to_string(repo().join("prompts/resume-pause.txt")).unwrap();
    assert_eq!(std::fs::read_to_string(side.join("phases/build/prompt-2.txt")).unwrap(), resume);
    assert!(r.fake_log.iter().all(|x| x["authOk"] == true));
    no_attribution(&r);
    let events = jsonl(&r.dir.join("plan-state/events.jsonl"));
    assert_eq!(events.iter().map(|e| e["event"].as_str().unwrap()).collect::<Vec<_>>(), ["phase-end", "match-end"]);
    let needles = vec![secret.clone(), base64(secret.as_bytes())];
    assert_eq!(hits(&r.dir, &r.dir.join("secrets/token"), &needles), Vec::<PathBuf>::new());
}

#[test]
fn a_lane_whose_socket_cannot_listen_fails_at_once_with_the_reason() {
    // The match folder is deep and the temp folder too long for the short socket folder: no socket path fits. The lane
    // fails its turn at once as our side's (a void turn, no model request), and says why in the ledger and the flags.
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t0 = std::time::Instant::now();
    let Some((r, _)) = play("no-listen", Login::ApiKey, steps(None), Case { deep: true, long_tmp: true, ..PLAIN }) else { return };
    assert!(t0.elapsed().as_secs() < 60, "took {:?}", t0.elapsed());
    assert_eq!(r.result["label"], "void", "{:#}", r.result);
    assert!(r.fake_log.is_empty(), "no request reached the upstream: {:#?}", r.fake_log);
    let infra: Vec<Value> = jsonl(&r.out.join("sides/A/phases/build/ledger.jsonl")).into_iter().filter(|x| x["type"] == "infra").collect();
    let what = infra.first().map(|x| x["what"].as_str().unwrap().to_string()).unwrap_or_default();
    assert!(what.starts_with("the proxy can't listen: the socket path ") && what.contains("bytes, and a unix socket path must fit in 107"), "{infra:?}");
    assert!(what.contains("set TMPDIR to a shorter one"), "{what}");
    let flags = r.result["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("the proxy can't listen"), "{flags}");
}

/// A link the model left where the lane writes its CLI's settings: break 1's lane meets it. The side's own failure:
/// the break ends with no request and no void, round 2 plays the pack's empty script, and the match is rated.
/// Were it a void, every resume would meet the link too, and a model could void a match it is losing.
fn assert_home_refused(out: &Path, result: &Value, file: &str) {
    let a = &result["sides"]["A"];
    assert_eq!(result["label"], "rated", "{result:#}");
    assert_eq!(a["label"], "records-refused", "{a:#}");
    assert_eq!(result["rounds"].as_array().unwrap().len(), 2, "round 2 is played: {result:#}");
    let brk = a["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "break-1").unwrap();
    assert_eq!((brk["ended"].as_str(), brk["voids"].as_u64(), brk["launches"].as_u64()), (Some("home-refused"), Some(0), Some(1)), "{brk:#}");
    assert!(brk["ledger"]["infra"].as_array().unwrap().is_empty(), "{brk:#}");
    let why = brk["ledger"]["host_refused"][0].as_str().unwrap_or("");
    assert!(why.starts_with(&format!("home/{file}: is a symbolic link")), "{brk:#}");
    let flags = a["flags"].to_string();
    assert!(flags.contains(&format!("break-1: the side's own failure: home/{file}: is a symbolic link")) && flags.contains("rounds 2 to 2 are played with no script"), "{flags}");
    let r2 = a["scripts"].as_array().unwrap().iter().find(|s| s["round"] == 2).unwrap();
    assert!(r2["script"].as_str().unwrap().ends_with("handed-in/no-script.js"), "{r2}");
    assert!(std::fs::symlink_metadata(out.join("sides/A/home").join(file)).unwrap().file_type().is_symlink(), "the host followed and replaced nothing");
}

#[test]
fn a_link_where_the_lane_writes_the_cli_settings_is_the_sides_failure() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // the model's own Bash leaves the link in the build; the break's lane write of home/.claude/settings.json meets it
    let plant = "cp example/tank.js tank.js && arena check && rm -f /home/model/.claude/settings.json && ln -s /work/x /home/model/.claude/settings.json && ls -l /home/model/.claude/settings.json";
    let st = json!([{"tool": "Bash", "input": {"command": plant}}, {"text": "Done: tank.js is the example."}]);
    let Some((r, _)) = play("home-link", Login::ApiKey, st, PLAIN) else { return };
    assert_eq!(r.result["sides"]["A"]["phases"][0]["check"]["ok"], true, "{:#}", r.result);
    assert_home_refused(&r.out, &r.result, ".claude/settings.json");
    assert_eq!(r.fake_log.iter().filter(|x| x["main"] == true).count(), 2, "the break sent no request: {:#?}", r.fake_log);
}
