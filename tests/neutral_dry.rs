//! The neutral harness's dry run (step N5): whole matches of three rounds (two breaks) between two scripted models, each side
//! on its own FAKE upstream (lanes/lib/test/fake-anthropic.js, fake-responses.js, on unix sockets). No model is called, no
//! network is used, and the logins are random test secrets. Three matches (and a fourth with a trim, below):
//!
//!   1. neutral against neutral on both protocols: `api-key/neutral-claude` (Messages) against `api-key/neutral-openai`
//!      (Responses), each with its own scripted model and its own tank;
//!   2. native against neutral, the shape of the first experiment (design 9): the same model and effort on `api-key/claude`
//!      (the real Claude Code CLI in the box) and on `api-key/neutral-claude`;
//!   3. native against neutral on OpenAI: the same model and effort on `api-key/codex` (the real pinned Codex CLI in the box)
//!      and on `api-key/neutral-openai`, both on the Responses protocol, every reply with a reasoning item.
//!
//! Each match must come out as a real one: rated, both sides completed, a replay page and a stat sheet, the harness of each
//! side on every page, one cell per harness, and a break story that names what each side did in each break (practice
//! battles, self-play, edits). The folders stay in `target/test-neutral-dry/<name>/match` for the dry-run notes.
//! Without node or bwrap (and, for the second, the Claude Code CLI; for the third, the Codex CLI) the tests say so and pass
//! without running.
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
        v.pointer("/lanes/api-key~1claude/cli").and_then(Value::as_str).map(expand)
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

fn secret() -> String {
    let mut raw = [0u8; 24];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut raw).unwrap();
    format!("bb1test-{}", hex(&raw))
}

fn jsonl(p: &Path) -> Vec<Value> {
    std::fs::read_to_string(p).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn read_json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

/// The fake upstream, stopped when dropped (also when an assert fails half-way).
struct Fake(Child);
impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The pinned Codex CLI to test with (BB_CODEX_CLI, or the settings' lanes["api-key/codex"].cli or lanes["plan/codex"].cli,
/// one binary for both lanes), or None (the test is skipped and says why).
fn codex_cli() -> Option<PathBuf> {
    let from_settings = || -> Option<PathBuf> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("battlebench.local.json")).ok()?).ok()?;
        ["/lanes/api-key~1codex/cli", "/lanes/plan~1codex/cli"].iter().find_map(|k| v.pointer(k).and_then(Value::as_str)).map(expand)
    };
    let p = std::env::var_os("BB_CODEX_CLI").map(PathBuf::from).or_else(from_settings)?;
    p.is_file().then_some(p)
}

/// How a model's calls are written: the neutral harness's five tools (Messages or Responses), Claude Code's, or Codex's
/// (its one `exec` tool running a shell command or apply_patch; it has no read tool, so a read is `cat`).
#[derive(Clone, Copy, PartialEq)]
enum Dialect {
    Neutral,
    NeutralResponses,
    ClaudeCode,
    Codex,
}


/// Two small tanks the scripted models write (each reads `DRIVE`, which its edits change). Both call Math.random, so the
/// three battles of a round differ (a script that never calls it plays the same battle three times).
const CHARGER: &str = r#"// charger: drives at the enemy when it is in sight, else at the middle of the arena, and fires when loaded
const DRIVE = 0.6;
let goal;
function setup(game) { goal = { x: game.width / 2, y: game.height / 2 }; }
const bearing = (a, b) => Math.atan2(b.y - a.y, b.x - a.x) * 180 / Math.PI;
function tick(view) {
  const me = view.me, e = view.enemy;
  const o = { drive: DRIVE + Math.random() * (1 - DRIVE), body: bearing(me, e || goal) };
  if (view.last.some(x => x.type === "bump")) o.body = me.hull + 90 + Math.random() * 40;
  if (e) { o.turret = bearing(me, e); o.fire = me.reload === 0; }
  return o;
}
"#;

const CAMPER: &str = r#"// camper: creeps to the middle, then sits and sweeps its turret; fires on sight
const DRIVE = 0.3;
let goal, phase;
function setup(game) { goal = { x: game.width / 2, y: game.height / 2 }; phase = Math.random() * 360; }
const bearing = (a, b) => Math.atan2(b.y - a.y, b.x - a.x) * 180 / Math.PI;
function tick(view) {
  const me = view.me, e = view.enemy;
  const far = Math.hypot(goal.x - me.x, goal.y - me.y) > 3;
  const o = { drive: far ? DRIVE : 0, body: bearing(me, goal), turret: (phase + view.tick * 4) % 360 };
  if (e) { o.turret = bearing(me, e); o.fire = me.reload === 0; }
  return o;
}
"#;

/// One scripted model: its tank's drive in the build, then in each break (the edits it makes).
struct Model {
    dialect: Dialect,
    tank: &'static str,
    drive: [&'static str; 3],
    /// Every shell command also prints this many characters of numbers, so the conversation grows (the trim's dry match).
    bulk: usize,
    /// Shell calls added to the build (each with the bulk), so that the oldest results are out of the trim's reach (the newest ten are kept).
    extra: usize,
}

impl Model {
    fn call(&self, i: usize, tool: &str, input: Value) -> Value {
        let name = match (self.dialect, tool) {
            (Dialect::ClaudeCode, "shell") => "Bash",
            (Dialect::ClaudeCode, "read") => "Read",
            (Dialect::ClaudeCode, "edit") => "Edit",
            (Dialect::ClaudeCode, "write") => "Write",
            (_, "write") => "write_file",
            (_, "shell") => "shell",
            (_, "read") => "read_file",
            (_, "edit") => "edit_file",
            (_, t) => t,
        };
        match self.dialect {
            Dialect::NeutralResponses => {
                // each call comes with a reasoning item, as a reasoning model's replies do: its encrypted content goes back
                json!({"items": [{"type": "reasoning", "encrypted_content": format!("ENC-{i}")}, {"type": "function_call", "name": name, "input": input}]})
            }
            Dialect::Neutral if i % 3 == 0 => {
                json!({"blocks": [{"type": "thinking", "thinking": "Let me look first, then change one thing.", "signature": format!("SIG-{i}")}, {"type": "tool_use", "name": name, "input": input}]})
            }
            _ => json!({"tool": name, "input": input}),
        }
    }

    fn sh(&self, i: usize, command: &str) -> Value {
        let command = if self.bulk > 0 { format!("{command}; seq 1 4000 | tr '\\n' ' ' | head -c {}", self.bulk) } else { command.to_string() };
        if self.dialect == Dialect::Codex {
            return json!({"tool": "Bash", "input": {"command": command}});
        }
        self.call(i, "shell", json!({"command": command}))
    }

    fn read(&self, i: usize, path: &str) -> Value {
        if self.dialect == Dialect::Codex {
            return json!({"tool": "Bash", "input": {"command": format!("cat {path}")}});
        }
        let key = if self.dialect == Dialect::ClaudeCode { "file_path" } else { "path" };
        self.call(i, "read", json!({ key: path }))
    }

    fn write_tank(&self, i: usize) -> Value {
        if self.dialect == Dialect::Codex {
            let lines: String = self.tank.lines().map(|l| format!("+{l}\n")).collect();
            return json!({"patch": format!("*** Begin Patch\n*** Add File: tank.js\n{lines}*** End Patch\n")});
        }
        let key = if self.dialect == Dialect::ClaudeCode { "file_path" } else { "path" };
        self.call(i, "write", json!({ key: "/work/tank.js", "content": self.tank }))
    }

    /// Changes the tank's `DRIVE`.
    fn edit(&self, i: usize, old: &str, new: &str) -> Value {
        let (old, new) = (format!("const DRIVE = {old};"), format!("const DRIVE = {new};"));
        if self.dialect == Dialect::Codex {
            return json!({"patch": format!("*** Begin Patch\n*** Update File: tank.js\n@@\n-{old}\n+{new}\n*** End Patch\n")});
        }
        if self.dialect == Dialect::ClaudeCode {
            self.call(i, "edit", json!({"file_path": "/work/tank.js", "old_string": old, "new_string": new}))
        } else {
            self.call(i, "edit", json!({"path": "/work/tank.js", "old_text": old, "new_text": new}))
        }
    }

    /// The end of a turn: `end_turn` for the neutral harness, a plain answer for Claude Code and Codex.
    fn end(&self, i: usize) -> Value {
        if matches!(self.dialect, Dialect::ClaudeCode | Dialect::Codex) {
            json!({"text": "Done."})
        } else {
            self.call(i, "end_turn", json!({}))
        }
    }

    /// The model's replies in order, one per main request: the build, break 1, break 2.
    fn steps(&self) -> Value {
        let d = self.drive;
        let mut s: Vec<Box<dyn Fn(usize) -> Value + '_>> = vec![];
        // the build: its own tank, a check, one battle against still, an edit, a few battles against wander, the end
        let init = self.tank.split("const DRIVE = ").nth(1).and_then(|t| t.split(';').next()).unwrap().to_string();
        s.push(Box::new(|i| self.write_tank(i)));
        s.push(Box::new(|i| self.sh(i, "arena check && budget && arena battle --vs still --map 3 | tail -2")));
        for n in 0..self.extra {
            s.push(Box::new(move |i| self.sh(i, &format!("ls /work/example | head -{}", n + 1))));
        }
        s.push(Box::new(move |i| self.edit(i, &init, d[0])));
        s.push(Box::new(|i| self.sh(i, "arena series --vs wander --maps 3 | head -8")));
        s.push(Box::new(|i| self.end(i)));
        // break 1: read the round's record and the script, keep a copy, edit, play the copy against the edit, practise, note
        s.push(Box::new(|i| self.read(i, "/work/rounds/1/summary.md")));
        s.push(Box::new(|i| self.read(i, "/work/tank.js")));
        s.push(Box::new(|i| self.sh(i, "mkdir -p versions && cp tank.js versions/v1.js")));
        s.push(Box::new(move |i| self.edit(i, d[0], d[1])));
        s.push(Box::new(|i| self.sh(i, "arena series --vs versions/v1.js --maps 3 | head -6")));
        s.push(Box::new(|i| self.sh(i, "arena battle --vs rush --map 4 | tail -1")));
        s.push(Box::new(|i| self.sh(i, "mkdir -p notes && echo 'round 1: held the middle' > notes/round-1.md && budget")));
        s.push(Box::new(|i| self.end(i)));
        // break 2: read the record, practise against a harder bot, edit, check, end
        s.push(Box::new(|i| self.read(i, "/work/rounds/2/summary.md")));
        s.push(Box::new(|i| self.sh(i, "arena series --vs hunter --maps 3 | head -6")));
        s.push(Box::new(|i| self.read(i, "/work/tank.js")));
        s.push(Box::new(move |i| self.edit(i, d[1], d[2])));
        s.push(Box::new(|i| self.sh(i, "arena check")));
        s.push(Box::new(|i| self.end(i)));
        let step = |i: usize, f: &Box<dyn Fn(usize) -> Value + '_>| {
            let mut v = f(i);
            if self.dialect == Dialect::Codex {
                // every Codex reply starts with a reasoning item, as on the neutral side (fake-responses.js `encrypted`)
                v["encrypted"] = json!(format!("ENC-{i}"));
            }
            v
        };
        Value::Array(s.iter().enumerate().map(|(i, f)| step(i, f)).collect())
    }
}

/// A fake upstream on its own socket, playing `steps` as `model`.
fn fake(dir: &Path, name: &str, responses: bool, model: &str, steps: Value, secret: &str, tokens_per_char: Option<f64>) -> (Fake, PathBuf) {
    let sock = dir.join(format!("{name}.sock"));
    let mut script = json!({
        "log": dir.join(format!("{name}.log")), "tokenSha256": hex(&Sha256::digest(secret.as_bytes())),
        "model": model, "byCall": true, "steps": steps, "meterFile": dir.join(format!("{name}-meter.json")), "logBodies": true,
    });
    if let Some(k) = tokens_per_char {
        // the request's tokens follow the size of the conversation sent, so a trim shows in the next request's count
        script["tokensPerChar"] = json!(k);
    }
    std::fs::write(dir.join(format!("{name}.json")), script.to_string()).unwrap();
    let js = if responses { "lanes/lib/test/fake-responses.js" } else { "lanes/lib/test/fake-anthropic.js" };
    let mut child = Command::new("node").arg(repo().join(js)).arg(dir.join(format!("{name}.json"))).arg(&sock).stdout(Stdio::piped()).spawn().unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
    assert_eq!(first.trim(), "ready");
    (Fake(child), sock)
}

/// One side of a dry match: its lane, model, effort, and the scripted model behind its fake upstream.
struct Side {
    lane: &'static str,
    model: &'static str,
    responses: bool,
    key_env: &'static str,
    script: Model,
}

impl Side {
    fn spec(&self) -> String {
        format!("{}:{}:medium", self.lane, self.model)
    }
}

struct Dry {
    dir: PathBuf,
    out: PathBuf,
    result: Value,
    fakes: [Vec<Value>; 2],
    runner_out: String,
}

/// Plays a match of three rounds with three battles each between the two scripted sides.
fn play(name: &str, a: &Side, b: &Side) -> Option<Dry> {
    play_with(name, a, b, &Opts { tokens_per_char: None, usd: [1.0, 0.5] })
}

/// What a dry match changes: how the fakes count tokens, and the money caps of a build and of a break (a long conversation
/// costs real-looking dollars on paper, and the caps must not stop it).
struct Opts {
    tokens_per_char: Option<f64>,
    usd: [f64; 2],
}

fn play_with(name: &str, a: &Side, b: &Side, o: &Opts) -> Option<Dry> {
    if !have("node") || !have("bwrap") {
        eprintln!("no node or bwrap: skipped");
        return None;
    }
    let cli = if a.lane == "api-key/claude" || b.lane == "api-key/claude" {
        let Some(c) = cli() else {
            eprintln!("no Claude Code CLI (BB_CLAUDE_CLI or lanes[\"api-key/claude\"].cli in battlebench.local.json): skipped");
            return None;
        };
        Some(c)
    } else {
        None
    };
    let codex = if a.lane == "api-key/codex" || b.lane == "api-key/codex" {
        let Some(c) = codex_cli() else {
            eprintln!("no Codex CLI (BB_CODEX_CLI, or lanes[\"api-key/codex\"].cli or lanes[\"plan/codex\"].cli in battlebench.local.json): skipped");
            return None;
        };
        Some(c)
    } else {
        None
    };
    let dir = repo().join("target/test-neutral-dry").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sa = secret();
    let sb = if a.key_env == b.key_env { sa.clone() } else { secret() };
    let (fa, sock_a) = fake(&dir, "fake-a", a.responses, a.model, a.script.steps(), &sa, o.tokens_per_char);
    let (fb, sock_b) = fake(&dir, "fake-b", b.responses, b.model, b.script.steps(), &sb, o.tokens_per_char);

    let mut cfg: Value = read_json(&repo().join("config.example.json"));
    cfg["workbench"] = json!(dir.join("no-workbench"));
    if let Some(c) = &cli {
        cfg["lanes"]["api-key/claude"]["cli"] = json!(c);
    }
    if let Some(c) = &codex {
        cfg["lanes"]["api-key/codex"]["cli"] = json!(c);
    }
    cfg["lanes"][a.lane]["upstream"] = json!(format!("unix:{}", sock_a.display()));
    cfg["lanes"][b.lane]["upstream"] = json!(format!("unix:{}", sock_b.display()));
    std::fs::write(dir.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    let deal = json!({
        "format": "bb1-deal/1", "name": "dry-run", "note": "the neutral harness's dry run: three rounds of three battles, short limits",
        "rounds": 3, "battles": 3, "build": {"time_s": 150, "usd": o.usd[0]}, "break": {"time_s": 120, "usd": o.usd[1]}, "retry": {"time_s": 30},
        "stall_s": 120, "grace_s": 20, "void_resumes": 0, "max_pauses": 0, "meter_every_s": 2,
    });
    std::fs::write(dir.join("deal.json"), deal.to_string()).unwrap();

    let out = dir.join("match");
    let mut c = Command::new("nice");
    c.args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", &a.spec(), "--b", &b.spec(), "--deal"])
        .arg(dir.join("deal.json"))
        .arg("--out")
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", dir.join("config.json"))
        .env_remove("BB_HOOK")
        .env_remove("BB_CLAUDE_CLI")
        .env_remove("BB_CLAUDE_UPSTREAM")
        .env_remove("BB_CODEX_UPSTREAM")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY");
    // each lane's key is its own variable; two lanes that share a variable (Claude Code and the neutral Claude lane) share the secret
    c.env(a.key_env, &sa);
    if b.key_env != a.key_env {
        c.env(b.key_env, &sb);
    }
    let run = c.output().unwrap();
    drop((fa, fb));
    let runner_out = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "{runner_out}\n{}", std::fs::read_to_string(out.join("runner.log")).unwrap_or_default());
    let result = read_json(&out.join("result.json"));
    let fakes = [jsonl(&dir.join("fake-a.log")), jsonl(&dir.join("fake-b.log"))];
    // the secrets are nowhere in the folder
    for s in [&sa, &sb] {
        let hits = Command::new("grep").args(["-rlF", s]).arg(&dir).output().unwrap();
        assert!(hits.stdout.is_empty(), "a secret in {}", String::from_utf8_lossy(&hits.stdout));
    }
    Some(Dry { dir, out, result, fakes, runner_out })
}

/// What every dry match must show, whatever its lanes.
fn common(r: &Dry, harness: [&str; 2], cells: [&str; 2]) {
    assert_eq!(r.result["label"], "rated", "{:#}", r.result);
    for (k, side) in ["A", "B"].iter().enumerate() {
        let s = &r.result["sides"][side];
        assert_eq!(s["label"], "completed", "{side}: {s:#}");
        assert_eq!(s["phases"].as_array().unwrap().len(), 3, "a build and two breaks");
        assert!(s["phases"].as_array().unwrap().iter().all(|p| p["ended"] == "turn-ended"), "{side}: {:#}", s["phases"]);
        assert!(s["usd"].as_f64().unwrap() > 0.0);
        // no flag but what a dry match may raise (none is expected)
        let flags: Vec<&str> = s["flags"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(flags.is_empty(), "{side}: {flags:?}");
        assert_eq!(s["spec"]["harness"]["label"], harness[k], "{side}");
        assert_eq!(battlebench::season::cell_key(&s["spec"]), cells[k], "{side}");
        // every request reached its fake with the test login at the effort asked
        let log = &r.fakes[k];
        let main: Vec<&Value> = log.iter().filter(|x| x["main"] == true).collect();
        assert!(main.len() >= 19, "{side}: {} main requests", main.len());
        assert!(log.iter().all(|x| x["authOk"] == true), "{side}: a request without the test login");
        assert!(main.iter().all(|x| x["answer"] == 200 && x["effort"] == "medium"), "{side}");
    }
    assert_ne!(cells[0], cells[1]);
    // three rounds of three battles
    let rounds = r.result["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 3, "{:#}", r.result["rounds"]);
    // a replay page, a sheet page, the sheet's data and the summary, each with both harnesses
    for f in ["sheet.html", "sheet.json", "summary.md"] {
        let text = std::fs::read_to_string(r.out.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
        for h in harness {
            assert!(text.contains(h), "{f} does not name \"{h}\"");
        }
    }
    let sheet = read_json(&r.out.join("sheet.json"));
    for (k, side) in ["A", "B"].iter().enumerate() {
        let breaks = sheet["sides"][side]["breaks"].as_array().unwrap();
        assert_eq!(breaks.len(), 3, "{side}: the build and two breaks: {breaks:?}");
        assert!(sheet["sides"][side]["harness"].to_string().contains(harness[k]), "{side}: {}", sheet["sides"][side]["harness"]);
    }
}

fn dry_ready(name: &str) {
    eprintln!("dry match kept in target/test-neutral-dry/{name}/match");
}

#[test]
fn a_dry_match_between_the_neutral_harness_on_both_protocols() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let a = Side {
        lane: "api-key/neutral-claude", model: "claude-opus-5-5", responses: false, key_env: "ANTHROPIC_API_KEY",
        script: Model { dialect: Dialect::Neutral, tank: CHARGER, drive: ["0.7", "0.8", "0.85"], bulk: 0, extra: 0 },
    };
    let b = Side {
        lane: "api-key/neutral-openai", model: "gpt-6.3-astra", responses: true, key_env: "OPENAI_API_KEY",
        script: Model { dialect: Dialect::NeutralResponses, tank: CAMPER, drive: ["0.4", "0.5", "0.55"], bulk: 0, extra: 0 },
    };
    let Some(r) = play("neutral-vs-neutral", &a, &b) else { return };
    common(
        &r,
        ["Battle Bench harness 1", "Battle Bench harness 1"],
        ["bbn-1:claude-opus-5-5:medium", "bbn-1:gpt-6.3-astra:medium"],
    );
    dry_ready("neutral-vs-neutral");
    let _ = r.runner_out;
    let _ = r.dir;
}

#[test]
fn a_dry_match_between_claude_code_and_the_neutral_harness() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let a = Side {
        lane: "api-key/claude", model: "claude-opus-5-5", responses: false, key_env: "ANTHROPIC_API_KEY",
        script: Model { dialect: Dialect::ClaudeCode, tank: CHARGER, drive: ["0.7", "0.8", "0.85"], bulk: 0, extra: 0 },
    };
    let b = Side {
        lane: "api-key/neutral-claude", model: "claude-opus-5-5", responses: false, key_env: "ANTHROPIC_API_KEY",
        script: Model { dialect: Dialect::Neutral, tank: CAMPER, drive: ["0.4", "0.5", "0.55"], bulk: 0, extra: 0 },
    };
    let Some(r) = play("claude-code-vs-neutral", &a, &b) else { return };
    common(
        &r,
        ["Claude Code 2.1.300", "Battle Bench harness 1"],
        ["claude-code:claude-opus-5-5:medium", "bbn-1:claude-opus-5-5:medium"],
    );
    dry_ready("claude-code-vs-neutral");
}

#[test]
fn a_dry_match_between_codex_and_the_neutral_harness() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let a = Side {
        lane: "api-key/codex", model: "gpt-6.3-astra", responses: true, key_env: "OPENAI_API_KEY",
        script: Model { dialect: Dialect::Codex, tank: CHARGER, drive: ["0.7", "0.8", "0.85"], bulk: 0, extra: 0 },
    };
    let b = Side {
        lane: "api-key/neutral-openai", model: "gpt-6.3-astra", responses: true, key_env: "OPENAI_API_KEY",
        script: Model { dialect: Dialect::NeutralResponses, tank: CAMPER, drive: ["0.4", "0.5", "0.55"], bulk: 0, extra: 0 },
    };
    let Some(r) = play("codex-vs-neutral", &a, &b) else { return };
    common(&r, ["Codex 0.178.0", "Battle Bench harness 1"], ["codex:gpt-6.3-astra:medium", "bbn-1:gpt-6.3-astra:medium"]);
    let phases = ["build", "break-1", "break-2"];
    // the same scripted turns: as many requests on each side, at the same cost, and no compaction on either
    assert_eq!(r.fakes[0].len(), r.fakes[1].len(), "the two sides made a different number of requests");
    assert!(r.fakes.iter().flatten().all(|x| x["main"] == true && x["compaction"] != true), "a request that is not the model's turn");
    let usd = |s: &str| r.result["sides"][s]["usd"].as_f64().unwrap();
    assert!((usd("A") - usd("B")).abs() < 1e-9, "A ${} against B ${}", usd("A"), usd("B"));
    for side in ["A", "B"] {
        assert!(r.result["sides"][side]["phases"].as_array().unwrap().iter().all(|p| p["compactions"] == 0), "{side}");
    }
    // both harnesses send back every reasoning item, in order, also after a break (Codex through `exec resume`)
    for (k, side) in ["A", "B"].iter().enumerate() {
        for (n, x) in r.fakes[k].iter().enumerate() {
            let back: Vec<String> = x["body"]["input"].as_array().unwrap().iter().filter(|i| i["type"] == "reasoning").map(|i| i["encrypted_content"].as_str().unwrap_or("").to_string()).collect();
            let want: Vec<String> = (0..n).map(|i| format!("ENC-{i}")).collect();
            assert_eq!(back, want, "{side}: request {n}");
        }
    }
    // Codex: the breaks resumed the build's thread, and every tool line has its start and end
    let codex = r.out.join("sides/A/phases");
    let thread = |p: &str| -> Option<String> {
        let log = std::fs::read_to_string(codex.join(p).join("lane.log")).unwrap();
        log.lines().find_map(|l| l.split(" codex resume ").nth(1)).map(|t| t.split_whitespace().next().unwrap().to_string())
    };
    let t1 = thread("break-1").expect("break 1 is not a resume");
    assert_eq!(thread("break-2").as_deref(), Some(t1.as_str()), "break 2 resumed another thread");
    assert!(r.fakes[0].iter().all(|x| x["body"]["prompt_cache_key"] == t1.as_str()), "Codex's cache key is its thread, in every request");
    // bbn sends its own: one per side, made by the lane, in the build and every break (the lead's call, 12-18)
    let key = read_json(&r.out.join("sides/B/lane/lane-info.json"))["promptCacheKey"].as_str().expect("bbn's lane names its cache key").to_string();
    assert!(r.fakes[1].iter().all(|x| x["body"]["prompt_cache_key"] == key.as_str()), "bbn's cache key in every request");
    assert_ne!(key, t1, "each side has its own key");
    for p in phases {
        let lines: Vec<Value> = jsonl(&codex.join(p).join("lane.out")).into_iter().filter(|x| x["type"] == "tool_use").collect();
        assert!(!lines.is_empty(), "{p}: no tool line");
        for x in &lines {
            let (st, en) = (x["s"].as_str().unwrap_or(""), x["t"].as_str().unwrap_or(""));
            assert!(!st.is_empty() && st <= en, "{p}: {x}");
        }
    }
    // the edits landed (apply_patch on the Codex side, edit_file on the neutral side)
    for (side, drive) in [("A", "0.85"), ("B", "0.55")] {
        let tank = std::fs::read_to_string(r.out.join(format!("sides/{side}/work/tank.js"))).unwrap();
        assert!(tank.contains(&format!("const DRIVE = {drive};")), "{side}: {tank}");
    }
    // the break story tells the same work on both sides: per phase, the same kinds of work, calls, battles and edits
    let sheet = read_json(&r.out.join("sheet.json"));
    for (n, p) in phases.iter().enumerate() {
        let of = |s: &str| {
            let b = &sheet["sides"][s]["breaks"][n];
            let kinds: Vec<(String, u64)> = b["kinds"].as_array().unwrap().iter().map(|k| (k["kind"].as_str().unwrap().to_string(), k["calls"].as_u64().unwrap())).collect();
            (kinds, b["calls"].clone(), b["battles"].clone(), b["edits"].clone())
        };
        assert_eq!(of("A"), of("B"), "{p}");
    }
    let kinds_1: Vec<&str> = sheet["sides"]["A"]["breaks"][1]["kinds"].as_array().unwrap().iter().filter_map(|k| k["kind"].as_str()).collect();
    for k in ["selfplay", "practice", "edit", "record"] {
        assert!(kinds_1.contains(&k), "break 1 does not name {k}: {kinds_1:?}");
    }
    dry_ready("codex-vs-neutral");
}

/// The context a main request reported: input and the cached parts.
fn context_of(x: &Value) -> u64 {
    let u = &x["usage"];
    ["input", "cacheRead", "cacheWrite", "cacheWrite_5m", "cacheWrite_1h"].iter().map(|k| u[k].as_u64().unwrap_or(0)).sum()
}

/// A whole match in which the conversations grow past the trim line. Every shell command also prints 5,000 characters, and the build has eight more of them (so the ten newest results the trim keeps are not all of the conversation), and
/// the fakes count tokens by the size of the request (3 tokens a character), so the context is what the harness really sent:
/// when the trim cuts old results, the next request's count falls. Both protocols, each with its own trim. The check is on
/// the record (ledger, result, sheet) and on what the model was sent.
#[test]
fn a_dry_match_with_a_trim() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let a = Side {
        lane: "api-key/neutral-claude", model: "claude-opus-5-5", responses: false, key_env: "ANTHROPIC_API_KEY",
        script: Model { dialect: Dialect::Neutral, tank: CHARGER, drive: ["0.7", "0.8", "0.85"], bulk: 5_000, extra: 8 },
    };
    let b = Side {
        lane: "api-key/neutral-openai", model: "gpt-6.3-astra", responses: true, key_env: "OPENAI_API_KEY",
        script: Model { dialect: Dialect::NeutralResponses, tank: CAMPER, drive: ["0.4", "0.5", "0.55"], bulk: 5_000, extra: 8 },
    };
    let Some(r) = play_with("neutral-with-a-trim", &a, &b, &Opts { tokens_per_char: Some(3.0), usd: [60.0, 40.0] }) else { return };
    common(
        &r,
        ["Battle Bench harness 1", "Battle Bench harness 1"],
        ["bbn-1:claude-opus-5-5:medium", "bbn-1:gpt-6.3-astra:medium"],
    );
    let sheet = read_json(&r.out.join("sheet.json"));
    let page = std::fs::read_to_string(r.out.join("sheet.html")).unwrap();
    for (k, side) in ["A", "B"].iter().enumerate() {
        // the record: trims in the phases' ledgers, none in the build (it never went past the line before its last request)
        let phases = r.result["sides"][side]["phases"].as_array().unwrap();
        let trims: Vec<u64> = phases.iter().map(|p| p["ledger"]["trims"]["count"].as_u64().unwrap()).collect();
        let cut: u64 = phases.iter().map(|p| p["ledger"]["trims"]["results"].as_u64().unwrap()).sum();
        assert!(trims.iter().sum::<u64>() >= 1, "{side}: no trim ran: {trims:?}");
        assert!(cut >= 1, "{side}");
        assert!(phases.iter().all(|p| p["compactions"] == 0), "{side}: the neutral harness never compacts");
        // the context really crossed the line, and a trim brought the next request down
        let main: Vec<&Value> = r.fakes[k].iter().filter(|x| x["main"] == true).collect();
        let ctx: Vec<u64> = main.iter().map(|x| context_of(x)).collect();
        assert!(ctx.iter().any(|&c| c > 160_000), "{side}: the context never passed the trim line: {ctx:?}");
        let fell = ctx.windows(2).any(|w| w[0] > 160_000 && w[1] < 135_000);
        assert!(fell, "{side}: no request after the line came back under the target (120,000, and the estimate's error): {ctx:?}");
        // a trim that says it reached its target is in the ledger
        let reached = (0..phases.len()).any(|k2| {
            let name = if k2 == 0 { "build".to_string() } else { format!("break-{k2}") };
            jsonl(&r.out.join(format!("sides/{side}/phases/{name}/ledger.jsonl"))).iter().any(|x| x["type"] == "trim" && x["reached"] == true)
        });
        assert!(reached, "{side}: no trim reached its target");
        // what the model was sent: every cut result is a stub in the last request, and every call still has its result
        let last = &main.last().unwrap()["body"];
        let sent = if k == 0 { last["messages"].to_string() } else { last["input"].to_string() };
        assert_eq!(sent.matches("[output removed to save room: ").count() as u64, cut, "{side}: stubs sent against results cut");
        let (calls, results) = if k == 0 { (sent.matches("\"type\":\"tool_use\"").count(), sent.matches("\"type\":\"tool_result\"").count()) } else { (sent.matches("\"type\":\"function_call\"").count(), sent.matches("\"type\":\"function_call_output\"").count()) };
        assert_eq!(calls, results, "{side}: a call lost its result");
        assert!(calls >= 15, "{side}: {calls} calls");
        if k == 1 {
            // the reasoning items stayed with their calls
            assert_eq!(sent.matches("\"type\":\"reasoning\"").count(), calls, "{side}: a reasoning item was lost");
        }
        // the sheet counts the trims of each break, and says so in words
        let n: u64 = sheet["sides"][side]["breaks"].as_array().unwrap().iter().map(|b| b["trims"].as_u64().unwrap_or(0)).sum();
        assert_eq!(n, trims.iter().sum::<u64>(), "{side}: the sheet's trims");
    }
    assert!(page.contains(" trim"), "the sheet says a trim ran");
    assert!(!page.contains("· no trims</") || page.matches("no trims").count() < page.matches("Context: ").count(), "some phase shows a trim");
    dry_ready("neutral-with-a-trim");
}
