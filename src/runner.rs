//! The match runner. `battlebench match` plays one match between two sides
//! and writes its folder. A side is a model through a lane (`lanes/<name>/`) or a house bot (`house:still`).
//!
//! The phases: the build, then five rounds with a break after each of the first four (design decision 1: all five
//! rounds are played). A round is the deal's `battles` battles (bb1: three) on the same map with the same scripts and
//! other battle seeds; the side with more battle points wins it (a win 1, a draw ½), and all of them are always played
//! (2026-12-17: "15 matches clustered as 3 matches per round and best of 3 wins the round on record").
//! Both sides work at the same time; a round starts when both have ended their turn or hit a limit.
//! In each turn the runner keeps the side's budget file, prices its ledger, and cuts it at the phase's time or money,
//! after a stall, or when our side failed (void: resumed at most `void_resumes` times).
//! A cut copies `tank.js` first, then sends SIGINT to the lane (which ends the model's turn) and kills the lane's
//! process group after `grace_s`. The handed-in script gets the load check (design 4.7) and one retry of 5 minutes.
//!
//! The match folder (private: it holds both scripts, the maps and their seeds):
//!   match.json     what was asked and what it ran on (maps and seeds, deal, sides, lanes, versions)
//!   runner.log     one line per event
//!   rounds/k/      round k: summary.json and summary.md (the battles and who won the round), and b/ for each battle b
//!                  (1, 2, 3): its neutral record, with both scripts in scripts/west.js and scripts/east.js
//!   sides/A|B/     work/ (the model's /work), home/, arena/ (socket), budget/, phases/<phase>/ (prompt, ledger, lane
//!                  output, phase.json), handed-in scripts, lane/ (the lane's own state), logs/
//!   result.json    labels (design 5.5), the score, every phase's time, money and limits hit (5.6)
//!   summary.md     the same in a few lines
//!
//! Host-only parts (a plan's usage meter, a quiet machine, rows for a usage ledger) are behind one optional hook (`hook` in the
//! local settings, or BB_HOOK): `hook precheck|meter|hold|event`, a JSON object on stdin and one on stdout (lanes/README.md,
//! "The hook"). A cap of the host's (a plan's night window or nightly share) is ours, not the model's (design 5.6): it
//! holds the whole match with both clocks stopped until the hook lets it go on, and cuts no side.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::boxes::{self, Config, ModelBox};
use crate::hostfile;
use crate::sandbox::Limits;
use crate::harness::Harness;
use crate::prices::{sum_ledger, Prices, Sum};

pub const SIDE_NAMES: [&str; 2] = ["A", "B"];

/// One side as asked on the command line: `LANE:MODEL[:EFFORT]` or `house:BOT`.
#[derive(Clone, Debug)]
pub enum SideSpec {
    Lane { lane: String, model: String, effort: Option<String> },
    House(String),
}

impl SideSpec {
    pub fn parse(s: &str) -> Result<SideSpec, String> {
        let parts: Vec<&str> = s.split(':').collect();
        match parts.as_slice() {
            ["house", bot] if crate::house::HOUSE.contains(bot) => Ok(SideSpec::House(bot.to_string())),
            ["house", bot] => Err(format!("house:{bot}: not a house bot ({})", crate::house::HOUSE.join(", "))),
            [lane, model] => Ok(SideSpec::Lane { lane: lane.to_string(), model: model.to_string(), effort: None }),
            [lane, model, effort] => Ok(SideSpec::Lane { lane: lane.to_string(), model: model.to_string(), effort: Some(effort.to_string()) }),
            _ => Err(format!("a side is LANE:MODEL[:EFFORT] or house:BOT, not {s:?}")),
        }
    }
    fn json(&self) -> Value {
        match self {
            SideSpec::Lane { lane, model, effort } => json!({"kind": "lane", "lane": lane, "model": model, "effort": effort}),
            SideSpec::House(b) => json!({"kind": "house", "bot": b}),
        }
    }
}

pub struct Opts {
    pub sides: [SideSpec; 2],
    pub deal: PathBuf,
    pub out: Option<PathBuf>,
    pub id: Option<String>,
    pub maps: Option<Vec<u64>>,
    pub seed: Option<u64>,
    pub wait: bool,
}

/// The deal: the limits of design 4.1/4.5 (deals/bb1.json), or a test deal in seconds.
#[derive(Clone, Debug)]
pub struct Deal {
    pub name: String,
    pub test: bool,
    pub rounds: u32,
    /// Battles in a round (default 1 for a deal file that doesn't say).
    pub battles: u32,
    pub build: (f64, f64),
    pub brk: (f64, f64),
    pub retry_s: f64,
    pub stall_s: f64,
    pub grace_s: f64,
    pub void_resumes: u32,
    pub max_pauses: u32,
    pub meter_every_s: f64,
    /// The longest a match may be held by the host's caps (seconds; default a week). Past it the match is void.
    pub hold_max_s: f64,
    pub raw: Value,
}

impl Deal {
    pub fn load(p: &Path) -> Result<Deal, String> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| format!("{}: {e}", p.display()))?;
        if v["format"] != "bb1-deal/1" {
            return Err(format!("{}: not a deal (format bb1-deal/1)", p.display()));
        }
        let f = |ptr: &str| v.pointer(ptr).and_then(Value::as_f64).ok_or(format!("{}: no {ptr}", p.display()));
        Ok(Deal {
            name: v["name"].as_str().unwrap_or("?").into(),
            test: v["test"].as_bool().unwrap_or(false),
            rounds: f("/rounds")? as u32,
            battles: match v.get("battles") {
                None => 1,
                Some(b) => b.as_u64().filter(|&b| (1..=9).contains(&b)).ok_or(format!("{}: battles must be 1 to 9", p.display()))? as u32,
            },
            build: (f("/build/time_s")?, f("/build/usd")?),
            brk: (f("/break/time_s")?, f("/break/usd")?),
            retry_s: f("/retry/time_s")?,
            stall_s: f("/stall_s")?,
            grace_s: f("/grace_s")?,
            void_resumes: f("/void_resumes")? as u32,
            max_pauses: f("/max_pauses")? as u32,
            meter_every_s: f("/meter_every_s")?,
            hold_max_s: v["hold_max_s"].as_f64().unwrap_or(7.0 * 86_400.0),
            raw: v,
        })
    }
}

fn now_unix() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Appends one JSON line to a file the lane writes too (its ledger), in one write. `writeln!` with a `Value` writes it
/// in many small pieces, and a line the lane's proxy appended at the same moment could land inside it (a torn line,
/// which every reader skips: a lost `pause-start` made a hold count as thinking).
fn append_line(p: &Path, v: &Value) -> std::io::Result<()> {
    std::fs::OpenOptions::new().append(true).open(p)?.write_all(format!("{v}\n").as_bytes())
}

pub(crate) fn iso_now() -> String {
    // UTC, seconds; no date crate: days from the epoch to y-m-d (the civil-from-days algorithm).
    let s = now_unix() as i64;
    let (days, rem) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", if m <= 2 { y + 1 } else { y }, m, d, rem / 3600, rem / 60 % 60, rem % 60)
}

pub fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// The workbench image's id: the start of the sha256 of its SHA256SUMS (the image's sums are beside its folder).
fn workbench_id(w: &Path) -> String {
    std::fs::read(w.join("../SHA256SUMS")).map(|b| sha_hex(&b)[..16].to_string()).unwrap_or("image".into())
}

fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut b);
    }
    u64::from_le_bytes(b)
}

/// The pack's id: the SHA-256 of its files' names and bytes, in order (design 4.3: part of the version id).
pub fn pack_id(pack: &Path) -> String {
    let mut files = vec![];
    fn walk(d: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut es: Vec<_> = std::fs::read_dir(d).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
        es.sort();
        for p in es {
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push((p.strip_prefix(base).unwrap().to_string_lossy().to_string(), std::fs::read(&p).unwrap_or_default()));
            }
        }
    }
    walk(pack, pack, &mut files);
    let mut h = Sha256::new();
    for (n, b) in files {
        h.update(n.as_bytes());
        h.update([0]);
        h.update((b.len() as u64).to_le_bytes());
        h.update(&b);
    }
    h.finalize().iter().take(8).map(|x| format!("{x:02x}")).collect()
}

/// Fills `{name}` in a prompt template.
/// The deal's numbers as TASK.md and the fixed messages say them (design 4.9: the model is told the limits it gets):
/// `{rounds}` (a word up to nine), `{build_minutes}`, `{build_usd}`, `{break_minutes}`, `{break_usd}`, `{retry_minutes}`.
/// TASK.md's sentence on what a round is: one battle, or several on the same map won on points.
fn round_rule(battles: u32) -> String {
    if battles == 1 {
        return "A round is one battle.".into();
    }
    let n = WORD_NUMBERS.get(battles as usize).copied().unwrap_or("several");
    // short sentences, one idea a line, wrapped under the list item the way the rest of TASK.md is
    format!(
        "A round is {n} battles on its map between the same two scripts.\n   \
         Only the seeds of the tanks' `Math.random` change from battle to battle.\n   \
         A battle won scores 1 point, and a draw scores ½. The side with more points wins the round.\n   \
         All {n} battles are played."
    )
}

const WORD_NUMBERS: [&str; 10] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];

pub fn deal_words(deal: &Deal) -> Vec<(&'static str, String)> {
    const WORDS: [&str; 10] = WORD_NUMBERS;
    let min = |s: f64| if s % 60.0 == 0.0 { format!("{}", s / 60.0) } else { format!("{:.1}", s / 60.0) };
    vec![
        ("rounds", WORDS.get(deal.rounds as usize).map(|w| w.to_string()).unwrap_or(deal.rounds.to_string())),
        ("round_rule", round_rule(deal.battles)),
        ("build_minutes", min(deal.build.0)),
        ("build_usd", usd_words(deal.build.1)),
        ("break_minutes", min(deal.brk.0)),
        ("break_usd", usd_words(deal.brk.1)),
        ("retry_minutes", min(deal.retry_s)),
    ]
}

/// Dollars as the messages say them: `15`, `0.50`.
pub fn usd_words(d: f64) -> String {
    if d.fract() == 0.0 {
        format!("{d:.0}")
    } else {
        format!("{d:.2}")
    }
}

pub fn fill(t: &str, vals: &[(&str, String)]) -> String {
    let mut s = t.to_string();
    for (k, v) in vals {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// The sentence of the break message about a round, from the neutral summary.json, for `slot`'s side (design 4.9).
pub fn result_sentence(summary: &Value, slot: usize) -> String {
    let me = crate::engine::SIDES[slot];
    let en = crate::engine::SIDES[1 - slot];
    let r = &summary["result"];
    let ticks = r["ticks"].as_u64().unwrap_or(1).max(1) as u32;
    let at = crate::fmt::clock(ticks - 1);
    let (am, ae) = (r["armour"][me].as_u64().unwrap_or(0), r["armour"][en].as_u64().unwrap_or(0));
    match (r["winner"].as_str(), r["how"].as_str().unwrap_or("")) {
        (None, "both-destroyed") => format!("a draw. Both tanks were destroyed at {at}."),
        (None, _) => format!("a draw on armour at the time limit ({at}): you {am}, the enemy {ae}."),
        (Some(w), "destroyed") if w == me => format!("you won. You destroyed the enemy at {at}; you had {am} armour left."),
        (Some(_), "destroyed") => format!("you lost. The enemy destroyed you at {at}; it had {ae} armour left."),
        (Some(w), _) if w == me => format!("you won on armour at the time limit ({at}): you {am}, the enemy {ae}."),
        (Some(_), _) => format!("you lost on armour at the time limit ({at}): you {am}, the enemy {ae}."),
    }
}

/// Points of a round's battles for (west, east), in halves: a win 2, a draw 1 each.
pub fn round_points(winners: &[Option<&str>]) -> [u32; 2] {
    let mut p = [0u32; 2];
    for w in winners {
        match w {
            Some("west") => p[0] += 2,
            Some("east") => p[1] += 2,
            _ => {
                p[0] += 1;
                p[1] += 1;
            }
        }
    }
    p
}

/// Half points as words: 3 -> "1.5".
pub fn halves(h: u32) -> String {
    if h % 2 == 0 { format!("{}", h / 2) } else { format!("{}.5", h / 2) }
}

/// The break message's sentence about a round of several battles, from the round's neutral summary.json (the one
/// `play_round` writes), for `slot`'s side: the round's result on points, then each battle's sentence.
pub fn round_sentence(round: &Value, slot: usize) -> String {
    let battles = round["battles"].as_array().cloned().unwrap_or_default();
    if battles.len() == 1 {
        return result_sentence(&battles[0], slot);
    }
    let (me, en) = (crate::engine::SIDES[slot], crate::engine::SIDES[1 - slot]);
    let pts = |s: &str| round["result"]["points_halves"][s].as_u64().unwrap_or(0) as u32;
    let (pm, pe) = (halves(pts(me)), halves(pts(en)));
    let head = match round["result"]["winner"].as_str() {
        Some(w) if w == me => format!("you won it on points, {pm} to {pe}."),
        Some(_) => format!("you lost it on points, {pm} to {pe}."),
        None => format!("a draw on points, {pm} to {pe}."),
    };
    let each: Vec<String> = battles.iter().enumerate().map(|(b, s)| format!("Battle {}: {}", b + 1, result_sentence(s, slot))).collect();
    format!("{head} {}", each.join(" "))
}

/// The refusal for a box with no node (`Runner::new`): what is missing, where the box looks, and how to give it one.
fn no_node_in_box(side: &str, lane: &str, image: Option<&Path>) -> String {
    let (system, fix) = match image {
        Some(w) => (format!("the workbench image {}", w.display()), "build the image again (workbench/build.sh)".to_string()),
        None => (
            "the host's /usr (no workbench image is set)".to_string(),
            "install node into /usr (a system package; a copy under your home folder is not in the box), or build the workbench image (workbench/build.sh) and set \"workbench\" in the settings".to_string(),
        ),
    };
    format!("side {side}'s box has no node: lane {lane} starts its bridge and harness with node inside the box, and the box's system is {system}, which has no executable usr/bin/node or usr/local/bin/node. This is the operator's setup, not the model's play: no model was asked and nothing was rated. To fix it, {fix}.")
}

/// The lane of a side: `lanes/<name>/lane.json`.
#[derive(Clone)]
struct Lane {
    dir: PathBuf,
    v: Value,
    name: String,
}

impl Lane {
    fn load(root: &Path, name: &str) -> Result<Lane, String> {
        // KIND/NAME: api-key/claude, plan/claude, test/standin (lanes/README.md)
        let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !matches!(name.split('/').collect::<Vec<_>>().as_slice(), [k, n] if ok(k) && ok(n)) {
            return Err(format!("lane {name:?}: KIND/NAME, such as api-key/claude"));
        }
        let dir = root.join("lanes").join(name);
        let f = dir.join("lane.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?).map_err(|e| format!("{}: {e}", f.display()))?;
        if v["format"] != "bb1-lane/1" {
            return Err(format!("{}: not a lane (format bb1-lane/1)", f.display()));
        }
        let kind = name.split('/').next().unwrap_or("");
        if v["kind"].as_str() != Some(kind) {
            return Err(format!("{}: its kind is not {kind:?}", f.display()));
        }
        // the harness is a variable of every result (neutral-harness design 7.1): every lane names it
        if Harness::from_json(&v["harness"]).is_none_or(|h| h.version.is_empty()) {
            return Err(format!("{}: no \"harness\": {{\"name\", \"version\"}} (the harness that runs the model is named in every lane, lanes/README.md)", f.display()));
        }
        Ok(Lane { dir, v, name: name.to_string() })
    }
    /// The harness this lane declares (`load` checked it is there).
    fn harness(&self) -> Harness {
        Harness::from_json(&self.v["harness"]).expect("a lane with a harness")
    }
    /// A test lane (stand-in) plays with bash alone in its box; every other lane starts node there.
    fn is_test(&self) -> bool {
        self.v["kind"] == "test"
    }
    fn secret_env(&self) -> Vec<String> {
        self.v["secret_env"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    }
    fn test_price(&self) -> Option<&Value> {
        self.v.get("test_price").filter(|_| self.v["kind"] == "test")
    }
    /// A plan lane runs on a subscription with a usage window: the hook's meter watches it. A test lane may ask for
    /// the same (`"metered": true`, lanes/test/metered) so the runner's hook interface can be tested without a model.
    fn plan(&self) -> bool {
        self.v["kind"] == "plan" || (self.v["kind"] == "test" && self.v["metered"] == true)
    }
}

/// What a running turn is cut for, and when the SIGINT went.
struct Cut {
    why: String,
    at: Instant,
    killed: bool,
}

impl Cut {
    /// A pause or a hold: the turn's clock stops at the SIGINT, and the turn is launched again later.
    fn stops_clock(&self) -> bool {
        self.why == "pause" || self.why == "hold"
    }
}

/// A turn's lane has exited: its clock stops, at the SIGINT of a pause or a hold and else now.
fn stop_clock(t: &mut Turn, cut: Option<&Cut>) {
    let pause_at = cut.filter(|c| c.stops_clock()).map(|c| c.at);
    t.used_s += t.launched.take().map(|l| pause_at.map_or(l.elapsed(), |p| p.saturating_duration_since(l)).as_secs_f64()).unwrap_or(0.0);
}

/// The match held by a cap of the host's (design 5.6, rule 3: our limit, not the model's). Every turn of the phase
/// waits with its clock stopped; the hook's `hold` answer says when the match goes on.
struct Hold {
    since: Instant,
    since_unix: f64,
    from: String,
    why: String,
    phase: String,
    next_ask: Instant,
    /// A hold from a lane (the plan's window ran out): with no hook answer it ends at this time (unix), not at once.
    until: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Main,
    Retry,
}

/// One side's turn in a build or a break (and its load-check retry).
struct Turn {
    slot: usize,
    phase: String,
    kind: Kind,
    dir: PathBuf,
    limit_s: f64,
    limit_usd: f64,
    used_s: f64,
    child: Option<Child>,
    launched: Option<Instant>,
    prompt: String,
    resume: bool,
    launches: u32,
    voids: u32,
    cut: Option<Cut>,
    paused: Option<(Instant, Option<f64>, String)>, // since, resume at (unix; None = when the hook says ok), why
    paused_s: f64,
    /// The part of paused_s the match was held (a cap of the host's).
    held_s: f64,
    /// Paused because the other side paused (design 4.2: a pause stops both sides' clocks); ready whenever it is.
    pause_follow: bool,
    last_act: Instant,
    act: u64,
    act_checked: Instant,
    ended: Option<String>,
    limits_hit: Vec<String>,
    handed_in: Option<PathBuf>,
    /// tank.js was over the sandbox's size limit (its size): not copied, and it fails the load check (design 4.7).
    too_big: Option<u64>,
    check: Option<(bool, String)>,
    retry_check: Option<(bool, String)>,
    infra_seen: usize,
    plan_limit_seen: usize,
    refused: Option<String>,
    /// Why the turn was cut for the side's disk cap (`over_disk`'s words).
    disk_over: Option<String>,
    sum: Sum,
    done: bool,
    started_unix: f64,
}

/// A side in the match.
struct Side {
    spec: SideSpec,
    lane: Option<Lane>,
    dir: PathBuf,
    arena: Option<Child>,
    arena_unit: Option<String>,
    /// The script that plays: the latest hand-in that passed the check (a path), or the house bot's name.
    script: Option<String>,
    label: Option<String>,
    phases: Vec<Value>,
    resumable: bool,
    kept_previous: Option<u32>,
    /// The round after which a host write into the side's folders was refused because of what the side left there:
    /// round k's records into its `work/`, or, at break k, its lane's write of the CLI's settings or session
    /// into its `home/` (a `host-refused` ledger line). From the next round on the side plays with no script and has no break.
    write_refused: Option<u32>,
    flags: Vec<String>,
    scripts: Vec<Value>,
}

impl Side {
    /// The side as match.json and result.json record it: what was asked, and the harness its lane declares. With `ran`,
    /// the version the lane wrote in its lane-info.json (what it really ran), when it wrote one.
    fn spec_json(&self, ran: bool) -> Value {
        let mut j = self.spec.json();
        if let Some(l) = &self.lane {
            let mut h = l.harness();
            if ran {
                h.seen = hostfile::read_host_text(&self.dir, "lane/lane-info.json", 64 * 1024).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["version"].as_str().filter(|s| !s.is_empty()).map(String::from));
            }
            j["harness"] = h.json();
        }
        j
    }
}

pub struct Runner {
    root: PathBuf,
    cfg: Config,
    exe: PathBuf,
    out: PathBuf,
    id: String,
    deal: Deal,
    prices: Prices,
    prices_file: PathBuf,
    sides: Vec<Side>,
    log: std::fs::File,
    hook: Option<PathBuf>,
    secrets: Vec<String>,
    pack_tank: Vec<u8>,
    pauses: u32,
    meter_at: Instant,
    held: Option<Hold>,
    holds: Vec<Value>,
    /// A lane's proxy saw the plan's usage window run out (a `plan-limit` line with `hold`): the match is held at the
    /// next look (run_turns), with the reason and the window's reset time when the provider gave one.
    lane_hold: Option<(String, Option<f64>)>,
    /// 0 in the build, k in break k (for the time a hold's match has left).
    phase_no: u32,
    /// The rounds played so far and the score, kept while the match plays, so a match that stops with an error still
    /// has them in result.json.
    rounds: Vec<Value>,
    score: [u32; 2],
    /// Where the match was when it was stopped (a signal to the runner): the phase and what each side's lane was doing
    /// (result.json `stopped`).
    stopped_in: Option<(String, [&'static str; 2])>,
}

impl Runner {
    fn log(&mut self, msg: &str) {
        let _ = writeln!(self.log, "{} {msg}", iso_now());
        if std::env::var_os("BB_QUIET").is_none() {
            // not eprintln!, which panics when stderr is gone (a chat that started the runner was restarted): the runner
            // must go on cutting its lanes
            let _ = writeln!(std::io::stderr(), "{msg}");
        }
    }

    /// A child's environment: the runner's own, without any secret a lane declares (only that lane's launch gets it).
    fn clean_env(&self, c: &mut Command, keep: &[String]) {
        for k in &self.secrets {
            if !keep.contains(k) {
                c.env_remove(k);
            }
        }
        c.env_remove("BB_ARENA_SOCKET");
    }

    /// Calls the optional hook. Returns its answer (JSON), or None when there is no hook or it said nothing.
    fn hook(&mut self, event: &str, input: &Value) -> Option<Value> {
        let h = self.hook.clone()?;
        let mut c = Command::new(&h);
        c.arg(event).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        self.clean_env(&mut c, &[]);
        c.env("BB_ROOT", &self.root);
        if let Some(f) = &self.cfg.file {
            c.env("BB_CONFIG", f);
        }
        let mut ch = match c.spawn() {
            Ok(ch) => ch,
            Err(e) => {
                self.log(&format!("hook {event}: can't start {}: {e}", h.display()));
                return None;
            }
        };
        if let Some(mut si) = ch.stdin.take() {
            let _ = si.write_all(input.to_string().as_bytes());
        }
        let o = ch.wait_with_output().ok()?;
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        if !o.status.success() {
            self.log(&format!("hook {event}: exit {:?}: {}", o.status.code(), String::from_utf8_lossy(&o.stderr).trim()));
        }
        serde_json::from_str(text.trim()).ok()
    }

    pub fn new(opts: &Opts) -> Result<Runner, String> {
        let root = boxes::root();
        let cfg = Config::load(&root)?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let deal = Deal::load(&opts.deal)?;
        let prices_file = cfg.path("/prices").ok_or("the settings name no price file (prices)")?;
        let prices = Prices::load(&prices_file)?;
        // The box runs the lane's bridge (and bbn) with node. A box without it is the operator's setup, never the side's
        // play: the match is refused here, before a folder is made, a model is asked or a side could be labelled.
        for (slot, spec) in opts.sides.iter().enumerate() {
            if let SideSpec::Lane { lane, .. } = spec {
                // a lane that doesn't load is refused below, with its own reason
                if Lane::load(&root, lane).is_ok_and(|l| !l.is_test()) && !crate::pack::box_can_run(boxes::workbench(&cfg).as_deref(), "node") {
                    return Err(no_node_in_box(SIDE_NAMES[slot], lane, boxes::workbench(&cfg).as_deref()));
                }
            }
        }
        let id = opts.id.clone().unwrap_or_else(|| format!("bb1-{}-{:08x}", iso_now().replace([':', '-'], "").trim_end_matches('Z'), random_u64() as u32));
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(format!("match id {id:?}: letters, digits, - and _ only"));
        }
        let out = match &opts.out {
            Some(o) => o.clone(),
            None => cfg.path("/matches").ok_or("the settings name no match folder (matches)")?.join(&id),
        };
        if out.join("match.json").exists() {
            return Err(format!("{} already holds a match", out.display()));
        }
        std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        let out = out.canonicalize().map_err(|e| e.to_string())?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(out.join("runner.log")).map_err(|e| e.to_string())?;
        let hook = std::env::var_os("BB_HOOK").map(PathBuf::from).or(cfg.path("/hook"));
        let mut sides = vec![];
        let mut secrets = vec![];
        for (slot, spec) in opts.sides.iter().enumerate() {
            let lane = match spec {
                SideSpec::Lane { lane, model, .. } => {
                    let l = Lane::load(&root, lane)?;
                    if let Some(ms) = l.v["models"].as_array() {
                        if !ms.iter().any(|m| m == model) {
                            return Err(format!("lane {lane} doesn't run {model}"));
                        }
                    }
                    if prices.row(model).is_none() && l.test_price().is_none() {
                        return Err(format!("no price row for {model} in {} (design 7.1: no row, no match)", prices_file.display()));
                    }
                    if l.test_price().is_some() && !deal.test {
                        return Err(format!("lane {lane} is a test lane: it plays only on a test deal"));
                    }
                    secrets.extend(l.secret_env());
                    Some(l)
                }
                SideSpec::House(_) => None,
            };
            let dir = out.join("sides").join(SIDE_NAMES[slot]);
            sides.push(Side {
                spec: spec.clone(),
                lane,
                dir,
                arena: None,
                arena_unit: None,
                script: None,
                label: None,
                phases: vec![],
                resumable: false,
                kept_previous: None,
                write_refused: None,
                flags: vec![],
                scripts: vec![],
            });
        }
        let pack_tank = std::fs::read(root.join("pack/tank.js")).map_err(|e| e.to_string())?;
        Ok(Runner { root, cfg, exe, out, id, deal, prices, prices_file, sides, log, hook, secrets, pack_tank, pauses: 0, meter_at: Instant::now(), held: None, holds: vec![], lane_hold: None, phase_no: 0, rounds: vec![], score: [0, 0], stopped_in: None })
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.out).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string())
    }

    // ---- set-up ------------------------------------------------------------------------------------------------

    /// The workspaces, the boxes and one practice arena per model side.
    fn set_up(&mut self, maps: &[u64], seed: u64) -> Result<(), String> {
        let pack = self.root.join("pack");
        hostfile::copy_tree_into(&pack, &self.out, "pack")?;
        let wb = boxes::workbench(&self.cfg);
        let etc = match &wb {
            Some(w) => w.join("etc"),
            None => {
                let e = self.out.join("box-etc");
                boxes::write_min_etc(&e).map_err(|e| e.to_string())?;
                e
            }
        };
        let arena_bin = self.exe.with_file_name("arena");
        if !arena_bin.is_file() {
            return Err(format!("no arena client at {} (cargo build -j 2 --release)", arena_bin.display()));
        }
        let mut caps = self.arena_caps();
        let box_caps = self.box_caps();
        let mut info_sides = BTreeMap::new();
        let mut seen_caps = BTreeMap::new();
        for i in 0..2 {
            let s = &self.sides[i];
            let mut sj = s.spec_json(false);
            if let Some(l) = &s.lane {
                sj["lane_json"] = l.v.clone();
            }
            info_sides.insert(SIDE_NAMES[i], sj);
            if s.lane.is_none() {
                continue;
            }
            let d = s.dir.clone();
            std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            for sub in ["work", "home", "arena", "budget", "phases", "lane", "logs", "handed-in"] {
                hostfile::make_dirs(&d, sub)?;
            }
            hostfile::copy_tree_into(&pack, &d, "work")?;
            // the side's TASK.md says this deal's numbers, as its first message does
            let task = std::fs::read_to_string(pack.join("TASK.md")).map_err(|e| e.to_string())?;
            hostfile::write_host_file(&d, "work/TASK.md", fill(&task, &deal_words(&self.deal)))?;
            // and its TOOLS.md lists the house bots this copy of the code has
            let tools = std::fs::read_to_string(pack.join("TOOLS.md")).map_err(|e| e.to_string())?;
            hostfile::write_host_file(&d, "work/TOOLS.md", crate::pack::tools_md_for(&tools, crate::pack::box_has(wb.as_deref(), "tsc")))?;
            for sub in ["rounds", "scripts", "notes"] {
                hostfile::make_dirs(&d, format!("work/{sub}"))?;
            }
            let bc = boxes::BoxCaps {
                memory_max: (box_caps["how"] == "systemd").then(|| box_caps["memory_max"].as_str().unwrap_or_default().to_string()),
                tmp_bytes: box_caps["tmp_bytes"].as_u64().unwrap_or(boxes::TMP_BYTES),
                file_bytes: self.disk_bytes(),
            };
            ModelBox { side: d.clone(), system: wb.clone().unwrap_or_default(), etc: etc.clone(), arena_bin: arena_bin.clone(), caps: bc }.save().map_err(|e| e.to_string())?;
            self.write_budget(i, &json!({"phase": "not started", "time_limit_s": 0, "time_used_s": 0, "money_used_usd": 0, "money_limit_usd": 0}));
            let seen = self.start_arena(i, &caps)?;
            seen_caps.insert(SIDE_NAMES[i], seen);
        }
        caps["seen"] = json!(seen_caps);
        let rev = Command::new("git").arg("-C").arg(&self.root).args(["rev-parse", "--short=12", "HEAD"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let dirty = Command::new("git").arg("-C").arg(&self.root).args(["status", "--porcelain", "--", "src", "pack", "lanes", "prompts", "js", "sandbox"]).output().map(|o| !o.stdout.is_empty()).unwrap_or(false);
        let info = json!({
            "format": "bb1-match/1",
            "id": self.id,
            "created": iso_now(),
            "sides": info_sides,
            "deal": self.deal.raw,
            "maps": maps,
            "seed": seed,
            "a_starts": "west",
            "versions": {
                "code": format!("{rev}{}", if dirty { "+dirty" } else { "" }),
                "pack": pack_id(&pack),
                "guest_sha256": crate::sandbox::guest_sha256(),
                "engine_sha256": crate::versions::engine_sha256(),
                "house_sha256": crate::versions::house_sha256(),
                "prices": self.prices_file.file_name().map(|n| n.to_string_lossy().to_string()),
                "workbench": match &wb { Some(w) => workbench_id(w), None => "host /usr".into() },
            },
            "arena_caps": caps,
            "box_caps": box_caps,
            "environment": crate::pack::environment(wb.as_ref().map(|w| workbench_id(w)).as_deref(), crate::pack::box_has(wb.as_deref(), "tsc"), &caps),
            "hook": self.hook.is_some(),
        });
        std::fs::write(self.out.join("match.json"), serde_json::to_string_pretty(&info).unwrap() + "\n").map_err(|e| e.to_string())?;
        Ok(())
    }

    /// How each arena's CPU share and memory are capped (design 2.7: 4 threads a side): a systemd user scope when the
    /// user manager answers, else none (said in match.json). Settings: `arena.cpu_quota_pct`, `arena.memory_max`,
    /// `arena.caps` ("systemd" or "none").
    fn arena_caps(&self) -> Value {
        let cpu = self.cfg.v.pointer("/arena/cpu_quota_pct").and_then(Value::as_u64).unwrap_or(400);
        let mem = self.cfg.v.pointer("/arena/memory_max").and_then(Value::as_str).unwrap_or("4G").to_string();
        let threads = self.cfg.v.pointer("/arena/threads").and_then(Value::as_u64).unwrap_or(4);
        let want = self.cfg.v.pointer("/arena/caps").and_then(Value::as_str).unwrap_or("systemd");
        let ok = want == "systemd" && systemd_scopes();
        json!({"how": if ok { "systemd" } else { "none" }, "asked": want, "cpu_quota_pct": cpu, "memory_max": mem, "threads": threads})
    }

    /// The model's box's caps (src/boxes.rs): its memory in a systemd user scope when the user manager answers, else
    /// none (said in match.json); /tmp's size; the side's disk cap, which is also its largest file. Settings: `box.caps`
    /// ("systemd" or "none"), `box.memory_max` (default 6G), `box.tmp_bytes` (default 2 GiB), `box.disk_bytes` (default
    /// 2 GiB). They are the host's settings, not the deal's: the deal's hash (the season's experiment key) stays as it was.
    fn box_caps(&self) -> Value {
        let mem = self.cfg.v.pointer("/box/memory_max").and_then(Value::as_str).unwrap_or("6G").to_string();
        let tmp = self.cfg.v.pointer("/box/tmp_bytes").and_then(Value::as_u64).unwrap_or(boxes::TMP_BYTES);
        let want = self.cfg.v.pointer("/box/caps").and_then(Value::as_str).unwrap_or("systemd");
        let ok = want == "systemd" && systemd_scopes();
        json!({"how": if ok { "systemd" } else { "none" }, "asked": want, "memory_max": mem, "tmp_bytes": tmp, "shm_bytes": boxes::SHM_BYTES, "file_bytes": self.disk_bytes(), "disk_bytes": self.disk_bytes()})
    }

    /// A side's disk cap: the bytes its home/ and work/ may hold together, and its largest file (settings
    /// `box.disk_bytes`, default 2 GiB). Past it is the side's own failure, never a void.
    fn disk_bytes(&self) -> u64 {
        self.cfg.v.pointer("/box/disk_bytes").and_then(Value::as_u64).unwrap_or(boxes::DISK_BYTES)
    }

    fn start_arena(&mut self, i: usize, caps: &Value) -> Result<Value, String> {
        let d = self.sides[i].dir.clone();
        let sock = d.join("arena/arena.sock");
        let threads = caps["threads"].as_u64().unwrap_or(4).to_string();
        let mut c;
        if caps["how"] == "systemd" {
            // a part of its own per run: two runs of the same match id (two checkouts' tests) must not share a scope name
            let unit = format!("bb-arena-{}-{}-{:08x}", self.id, SIDE_NAMES[i], random_u64() as u32);
            c = Command::new("systemd-run");
            c.args(["--user", "--scope", "--quiet", "--collect", &format!("--unit={unit}")]);
            c.arg("-p").arg(format!("CPUQuota={}%", caps["cpu_quota_pct"]));
            c.arg("-p").arg(format!("MemoryMax={}", caps["memory_max"].as_str().unwrap_or("4G")));
            c.args(["-p", "MemorySwapMax=0", "--"]);
            c.arg(&self.exe);
            self.sides[i].arena_unit = Some(unit);
        } else {
            c = Command::new(&self.exe);
        }
        // a socket left from an earlier run in this folder would pass the wait before the new arena is up
        match std::fs::remove_file(&sock) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("the arena of side {}: an old {}: {e}", SIDE_NAMES[i], sock.display())),
            _ => {}
        }
        c.args(["arena", "up", "--socket"]).arg(&sock).arg("--budget").arg(d.join("budget/budget.json")).args(["--threads", &threads]);
        let log = std::fs::File::create(d.join("logs/arena.log")).map_err(|e| e.to_string())?;
        c.stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log).stdin(Stdio::null());
        self.clean_env(&mut c, &[]);
        let child = c.spawn().map_err(|e| format!("the arena of side {}: {e}", SIDE_NAMES[i]))?;
        self.sides[i].arena = Some(child);
        let limit = self.cfg.v.pointer("/arena/start_s").and_then(Value::as_f64).unwrap_or(ARENA_START_S);
        let child = self.sides[i].arena.as_mut().expect("the arena child was just stored");
        wait_for_socket(&sock, child, &d.join("logs/arena.log"), Duration::from_secs_f64(limit))
            .map_err(|e| format!("the arena of side {} didn't start: {e}", SIDE_NAMES[i]))?;
        let pid = self.sides[i].arena.as_ref().map(|c| c.id()).unwrap_or(0);
        let seen = cgroup_limits(pid);
        self.log(&format!("side {}: arena up (pid {pid}, caps {}: {seen})", SIDE_NAMES[i], caps["how"]));
        Ok(seen)
    }

    fn stop_arenas(&mut self) {
        for s in &mut self.sides {
            if let Some(unit) = &s.arena_unit {
                let _ = Command::new("systemctl").args(["--user", "stop", &format!("{unit}.scope")]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
            if let Some(mut c) = s.arena.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// The budget file `budget` reads, replaced by rename.
    fn write_budget(&self, i: usize, v: &Value) {
        let d = self.sides[i].dir.join("budget");
        let tmp = d.join(".budget.json.new");
        if std::fs::write(&tmp, v.to_string() + "\n").is_ok() {
            let _ = std::fs::rename(&tmp, d.join("budget.json"));
        }
    }

    // ---- turns ---------------------------------------------------------------------------------------------------

    fn new_turn(&self, slot: usize, phase: &str, kind: Kind, prompt: String, limit_s: f64, limit_usd: f64) -> Turn {
        let sub = if kind == Kind::Retry { format!("{phase}-retry") } else { phase.to_string() };
        let dir = self.sides[slot].dir.join("phases").join(sub);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(self.sides[slot].dir.join("phases").join(phase).join("ledger.jsonl"));
        Turn {
            slot,
            phase: phase.into(),
            kind,
            dir,
            limit_s,
            limit_usd,
            used_s: 0.0,
            child: None,
            launched: None,
            prompt,
            resume: self.sides[slot].resumable,
            launches: 0,
            voids: 0,
            cut: None,
            paused: None,
            paused_s: 0.0,
            held_s: 0.0,
            pause_follow: false,
            last_act: Instant::now(),
            act: 0,
            act_checked: Instant::now(),
            ended: None,
            limits_hit: vec![],
            handed_in: None,
            too_big: None,
            check: None,
            retry_check: None,
            infra_seen: 0,
            plan_limit_seen: 0,
            refused: None,
            sum: Sum::default(),
            disk_over: None,
            done: false,
            started_unix: now_unix(),
        }
    }

    fn ledger_of(&self, t: &Turn) -> PathBuf {
        self.sides[t.slot].dir.join("phases").join(&t.phase).join("ledger.jsonl")
    }

    fn launch(&mut self, t: &mut Turn) -> Result<(), String> {
        let side = &self.sides[t.slot];
        let lane = side.lane.clone().expect("a lane side");
        let SideSpec::Lane { model, effort, .. } = side.spec.clone() else { unreachable!() };
        let n = t.launches + 1;
        let prompt = t.dir.join(format!("prompt-{n}.txt"));
        std::fs::write(&prompt, &t.prompt).map_err(|e| e.to_string())?;
        let launch = lane.dir.join(lane.v["launch"].as_str().unwrap_or("launch.sh"));
        let mut c = Command::new(&launch);
        let out = std::fs::OpenOptions::new().create(true).append(true).open(t.dir.join("lane.out")).map_err(|e| e.to_string())?;
        let err = std::fs::OpenOptions::new().create(true).append(true).open(t.dir.join("lane.err")).map_err(|e| e.to_string())?;
        c.stdin(Stdio::null()).stdout(out).stderr(err).process_group(0);
        self.clean_env(&mut c, &lane.secret_env());
        let env: Vec<(&str, String)> = vec![
            ("BB_ROOT", self.root.to_string_lossy().into()),
            ("BB_CONFIG", self.cfg.file.as_ref().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()),
            ("BB_LANE_DIR", lane.dir.to_string_lossy().into()),
            ("BB_LANE", lane.name.clone()),
            ("BB_MODEL", model.clone()),
            ("BB_EFFORT", effort.clone().unwrap_or_default()),
            ("BB_SIDE", side.dir.to_string_lossy().into()),
            ("BB_BOX_EXE", self.exe.to_string_lossy().into()),
            ("BB_MATCH", self.id.clone()),
            ("BB_PHASE", t.phase.clone()),
            ("BB_TURN", if t.kind == Kind::Retry { "retry".into() } else { "main".into() }),
            ("BB_PROMPT", prompt.to_string_lossy().into()),
            ("BB_RESUME", if t.resume { "1".into() } else { "0".into() }),
            ("BB_STATE", side.dir.join("lane").to_string_lossy().into()),
            ("BB_LEDGER", self.ledger_of(t).to_string_lossy().into()),
            ("BB_LIMIT_USD", format!("{}", t.limit_usd)),
            ("BB_PRICES", self.prices_file.to_string_lossy().into()),
            ("BB_LOG", t.dir.join("lane.log").to_string_lossy().into()),
        ];
        for (k, v) in env {
            c.env(k, v);
        }
        let child = c.spawn().map_err(|e| format!("lane {}: {e}", launch.display()))?;
        t.launches = n;
        t.launched = Some(Instant::now());
        t.last_act = Instant::now();
        t.cut = None;
        let msg = format!("side {} {}{}: lane started (launch {n}, pid {}{})", SIDE_NAMES[t.slot], t.phase, if t.kind == Kind::Retry { " retry" } else { "" }, child.id(), if t.resume { ", resumed" } else { "" });
        t.child = Some(child);
        self.sides[t.slot].resumable = true;
        self.log(&msg);
        Ok(())
    }

    fn running_s(&self, t: &Turn) -> f64 {
        let pause_at = t.cut.as_ref().filter(|c| c.stops_clock()).map(|c| c.at);
        t.used_s + t.launched.map(|l| pause_at.map_or(l.elapsed(), |p| p.saturating_duration_since(l)).as_secs_f64()).unwrap_or(0.0)
    }

    /// Activity: the lane's output and ledger, and the workspace's files (sizes and times).
    fn activity(&self, t: &Turn) -> u64 {
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let mut a = size(&t.dir.join("lane.out")) + size(&t.dir.join("lane.err")) + size(&self.ledger_of(t));
        // work/ is the box's while it runs: the walk never follows a link out of it
        let _ = hostfile::walk_tree(&self.sides[t.slot].dir, "work", 20_000, &mut |m| {
            if !m.is_dir() {
                let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
                a = a.wrapping_add(m.len()).wrapping_add(t);
            }
        });
        a
    }

    /// What the side's home/ and work/ hold on disk together (allocated blocks: a sparse file counts what it holds),
    /// when it is over the side's disk cap: in words, else None. A walk that meets DISK_WALK_MAX entries is over too
    /// (what is past them can't be counted), and so is one that couldn't read a folder (a side can make a folder it
    /// writes to and nothing lists, mode 0300): what is in it can't be counted either, so the cap fails closed. The
    /// walk follows no link out of the side's folder.
    fn over_disk(&self, slot: usize) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        let (mut bytes, mut n, mut unread) = (0u64, 0u32, 0u32);
        for sub in ["home", "work"] {
            match hostfile::walk_tree(&self.sides[slot].dir, sub, DISK_WALK_MAX, &mut |m| {
                n += 1;
                bytes = bytes.saturating_add(m.blocks().saturating_mul(512));
            }) {
                Ok(k) => unread += k,
                // a folder that isn't there holds nothing; one that is there and can't be opened can't be counted
                Err(_) => unread += u32::from(std::fs::symlink_metadata(self.sides[slot].dir.join(sub)).is_ok()),
            }
        }
        let cap = self.disk_bytes();
        if n >= DISK_WALK_MAX {
            Some(format!("home/ and work/ hold {DISK_WALK_MAX} files and folders or more, past what the disk cap can count"))
        } else if unread > 0 {
            Some(format!("{unread} folder{} in home/ and work/ can't be read, so what {} hold can't be counted against the side's disk cap of {cap} bytes", if unread == 1 { "" } else { "s" }, if unread == 1 { "it" } else { "they" }))
        } else if bytes > cap {
            Some(format!("home/ and work/ hold {bytes} bytes, over the side's disk cap of {cap} bytes"))
        } else {
            None
        }
    }

    /// After the side went over its disk cap: removes its files of FREE_MIN_BYTES or more from home/ and work/ (never
    /// through a link), so a disk it filled is the host's again and the match can go on. Said in runner.log.
    fn free_disk(&mut self, slot: usize) {
        let mut said = vec![];
        for sub in ["home", "work"] {
            match hostfile::remove_big_files(&self.sides[slot].dir, sub, FREE_MIN_BYTES, DISK_WALK_MAX) {
                Ok((0, _)) => {}
                Ok((n, b)) => said.push(format!("{n} from {sub}/ ({b} bytes)")),
                Err(e) => said.push(format!("{sub}/: {e}")),
            }
        }
        if !said.is_empty() {
            self.log(&format!("side {}: over its disk cap: removed its files of {FREE_MIN_BYTES} bytes or more: {}", SIDE_NAMES[slot], said.join(", ")));
        }
    }

    /// Copies `tank.js` as the turn's hand-in (design 4.5: first, before a cut's SIGINT).
    fn hand_in(&self, t: &mut Turn) {
        let side = &self.sides[t.slot].dir;
        let name = format!("{}{}.js", t.phase, if t.kind == Kind::Retry { "-retry" } else { "" });
        let dst = side.join("handed-in").join(name);
        t.too_big = None;
        t.handed_in = match hostfile::copy_out(side, "work/tank.js", &dst, Limits::BB1.source_bytes as u64) {
            Ok(hostfile::Copied::All) => Some(dst),
            Ok(hostfile::Copied::TooBig(n)) => {
                // over the limit: not copied whole and never read, and it fails the load check like any script that big
                let _ = std::fs::remove_file(&dst);
                t.too_big = Some(n);
                None
            }
            Err(e) => {
                // a tank.js that is there but isn't a plain file (a link, a FIFO): nothing was read or written, and the
                // turn failed with the reason (the side's failure, not the match's). Not there at all: the usual "no tank.js".
                if std::fs::symlink_metadata(side.join("work/tank.js")).is_ok() {
                    t.limits_hit.push(format!("{HOST_FILE_REFUSED}{e}"));
                }
                None
            }
        };
    }

    fn signal(pid: u32, sig: &str, group: bool) {
        let target = if group { format!("-{pid}") } else { pid.to_string() };
        let _ = Command::new("kill").args([&format!("-{sig}"), "--", &target]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }

    fn cut(&mut self, t: &mut Turn, why: &str) {
        if t.cut.is_some() || t.child.is_none() {
            return;
        }
        if why != "pause" && why != "hold" && why != "void" {
            self.hand_in(t);
        }
        let pid = t.child.as_ref().unwrap().id();
        Self::signal(pid, "INT", false);
        self.log(&format!("side {} {}: cut ({why}): SIGINT to the lane", SIDE_NAMES[t.slot], t.phase));
        t.cut = Some(Cut { why: why.into(), at: Instant::now(), killed: false });
    }

    fn budget_of(&self, t: &Turn) -> Value {
        json!({
            "phase": if t.kind == Kind::Retry { format!("{} (load-check retry)", t.phase) } else { t.phase.clone() },
            "time_used_s": (self.running_s(t) * 10.0).round() / 10.0,
            "time_limit_s": t.limit_s,
            "money_used_usd": (t.sum.spent() * 1e4).round() / 1e4,
            "money_limit_usd": t.limit_usd,
        })
    }

    /// The turn's money and requests from its phase's whole ledger, as it is now.
    fn sum_turn(&self, t: &mut Turn) {
        let tp = self.sides[t.slot].lane.as_ref().and_then(|l| l.test_price().cloned());
        t.sum = sum_ledger(&std::fs::read_to_string(self.ledger_of(t)).unwrap_or_default(), &self.prices, tp.as_ref());
    }

    /// One look at a running turn. Returns true when the turn is finished.
    fn poll(&mut self, t: &mut Turn) -> Result<bool, String> {
        if t.done {
            return Ok(true);
        }
        // a paused turn waits: run_turns resumes every paused turn of the phase together
        if t.paused.is_some() {
            return Ok(false);
        }
        self.sum_turn(t);
        let exited = match t.child.as_mut() {
            Some(c) => c.try_wait().map_err(|e| e.to_string())?,
            None => None,
        };
        if exited.is_some() {
            // the lane may have written its last lines (a host refusal, a refusal, the proxy's estimates) between the
            // read above and the exit: read the whole ledger again, now that nothing writes it, before anything is
            // classified or totalled from it
            self.sum_turn(t);
        }
        if let Some(r) = &t.sum.refused {
            t.refused.get_or_insert(r.clone());
        }
        if let Some(st) = exited {
            let code = st.code().unwrap_or(128);
            let cut = t.cut.take();
            // a pause stops the clock when the runner pauses, not when the lane has finished stopping
            stop_clock(t, cut.as_ref());
            t.child = None;
            let infra = t.sum.infra.len() > t.infra_seen;
            self.log(&format!("side {} {}: lane exited {code}{}", SIDE_NAMES[t.slot], t.phase, cut.as_ref().map(|c| format!(" after the cut ({})", c.why)).unwrap_or_default()));
            if let Some(c) = &cut {
                if c.why == "hold" || (c.why == "pause" && self.held.is_some()) {
                    t.paused = Some((c.at, None, "hold".into()));
                    return Ok(false);
                }
                if c.why == "pause" {
                    if t.pause_follow {
                        t.paused = Some((c.at, Some(0.0), "the other side's pause".into()));
                        return Ok(false);
                    }
                    let at = t.sum.plan_limit.as_ref().and_then(|p| p["reset_unix"].as_f64()).or(Some(now_unix() + self.deal.meter_every_s));
                    let hookwait = self.hook.is_some() && self.sides[t.slot].lane.as_ref().is_some_and(Lane::plan);
                    t.paused = Some((c.at, if hookwait { None } else { at }, "provider usage limit".into()));
                    return Ok(false);
                }
            }
            // a plan limit the lane exited on before a poll saw it while it ran (Codex ends its turn ~0.1 s after the
            // 429, so a runner slowed by load can miss it): the same hold or pause, not the end of the turn
            if cut.is_none() && t.sum.plan_limits > t.plan_limit_seen {
                t.plan_limit_seen = t.sum.plan_limits;
                let pl = t.sum.plan_limit.clone().unwrap_or_default();
                if pl["hold"] == true {
                    let why = format!("the plan's usage window ({})", pl["why"].as_str().unwrap_or("the lane's proxy saw it"));
                    let _ = append_line(&self.ledger_of(t), &json!({"type": "pause-start", "t": iso_now(), "why": format!("hold: {why}")}));
                    self.log(&format!("side {} {}: pause (hold: the lane exited on the plan's window)", SIDE_NAMES[t.slot], t.phase));
                    self.lane_hold.get_or_insert((why, pl["reset_unix"].as_f64()));
                    t.paused = Some((Instant::now(), None, "hold".into()));
                    return Ok(false);
                }
                self.pauses += 1;
                if self.pauses > self.deal.max_pauses {
                    t.ended = Some("window-out".into());
                    t.limits_hit.push("window-out".into());
                    self.hand_in(t);
                    return self.finish(t);
                }
                let why = "a provider usage limit (the lane exited on it)";
                let _ = append_line(&self.ledger_of(t), &json!({"type": "pause-start", "t": iso_now(), "why": why}));
                self.log(&format!("side {} {}: pause ({why})", SIDE_NAMES[t.slot], t.phase));
                t.pause_follow = false;
                let at = pl["reset_unix"].as_f64().or(Some(now_unix() + self.deal.meter_every_s));
                let hookwait = self.hook.is_some() && self.sides[t.slot].lane.as_ref().is_some_and(Lane::plan);
                t.paused = Some((Instant::now(), if hookwait { None } else { at }, "provider usage limit".into()));
                return Ok(false);
            }
            // past the side's disk cap, whatever the lane says (an ENOSPC it met is the side's doing): the side's own
            // failure, never a void. Every later launch would meet it too: the turn ends here.
            let over = cut.as_ref().filter(|c| c.why == "disk").and(t.disk_over.clone()).or_else(|| self.over_disk(t.slot));
            if let Some(what) = over {
                t.ended = Some(DISK_CAP.into());
                t.limits_hit.push(format!("the side's own failure: {what}"));
                self.free_disk(t.slot);
                return self.finish(t);
            }
            if let Some(what) = t.sum.host_refused.last().cloned() {
                // the lane couldn't write the CLI's settings or session into home/ because of what the side left there:
                // the side's own failure, not a void. Every later launch would meet it too: the turn ends here.
                t.ended = Some(HOME_REFUSED.into());
                t.limits_hit.push(format!("the side's own failure: {what}"));
                return self.finish(t);
            }
            if cut.as_ref().is_none_or(|c| c.why == "void") && (code == 75 || infra) {
                t.infra_seen = t.sum.infra.len();
                t.voids += 1;
                let what = t.sum.infra.last().cloned().unwrap_or(format!("the lane exited {code}"));
                if t.voids <= self.deal.void_resumes && t.sum.refused.is_none() {
                    self.log(&format!("side {} {}: our side failed ({what}); resuming ({} of {})", SIDE_NAMES[t.slot], t.phase, t.voids, self.deal.void_resumes));
                    t.prompt = std::fs::read_to_string(self.root.join("prompts/resume-void.txt")).unwrap_or_default();
                    t.resume = self.sides[t.slot].resumable;
                    self.launch(t)?;
                    return Ok(false);
                }
                t.ended = Some("void".into());
                t.limits_hit.push(format!("void: {what}"));
                return self.finish(t);
            }
            match &cut {
                Some(c) => {
                    t.ended = Some(c.why.clone());
                    if c.why == "time" || c.why == "money" || c.why == "window-out" {
                        t.limits_hit.push(c.why.clone());
                    }
                }
                None => {
                    t.ended = Some(if t.sum.limit { "money".into() } else { "turn-ended".into() });
                    if t.sum.limit {
                        t.limits_hit.push("money".into());
                    }
                    self.hand_in(t);
                }
            }
            return self.finish(t);
        }
        // still running
        self.write_budget(t.slot, &self.budget_of(t));
        if t.act_checked.elapsed() >= Duration::from_millis(500) {
            let a = self.activity(t);
            if a != t.act {
                t.act = a;
                t.last_act = Instant::now();
            }
            t.act_checked = Instant::now();
            if t.cut.is_none() {
                if let Some(what) = self.over_disk(t.slot) {
                    t.disk_over = Some(what);
                    self.cut(t, "disk");
                    self.free_disk(t.slot);
                }
            }
        }
        if let Some(c) = &mut t.cut {
            if !c.killed && c.at.elapsed().as_secs_f64() >= self.deal.grace_s {
                c.killed = true;
                let pid = t.child.as_ref().map(|c| c.id()).unwrap_or(0);
                Self::signal(pid, "KILL", true);
                let msg = format!("side {} {}: killed the lane's process group after {} s", SIDE_NAMES[t.slot], t.phase, self.deal.grace_s);
                self.log(&msg);
            }
            return Ok(false);
        }
        if t.sum.infra.len() > t.infra_seen {
            self.cut(t, "void");
        } else if t.sum.plan_limits > t.plan_limit_seen {
            t.plan_limit_seen = t.sum.plan_limits;
            let pl = t.sum.plan_limit.clone().unwrap_or_default();
            if pl["hold"] == true {
                // the plan's window is empty: our limit, not the model's (design 5.6), so the whole match holds
                let why = format!("the plan's usage window ({})", pl["why"].as_str().unwrap_or("the lane's proxy saw it"));
                self.lane_hold.get_or_insert((why, pl["reset_unix"].as_f64()));
            } else {
                self.pauses += 1;
                self.pause(t, "a provider usage limit (the lane's proxy saw it)");
            }
        } else if t.sum.limit || t.sum.spent() >= t.limit_usd {
            self.cut(t, "money");
        } else if self.running_s(t) >= t.limit_s {
            self.cut(t, "time");
        } else if t.last_act.elapsed().as_secs_f64() >= self.deal.stall_s {
            self.cut(t, "stall");
        }
        Ok(false)
    }

    /// Pauses a turn (its clock stops). `self.pauses` counts the match's pauses; past `max_pauses` it is a cut.
    fn pause(&mut self, t: &mut Turn, why: &str) {
        if self.pauses > self.deal.max_pauses {
            self.cut(t, "window-out");
            return;
        }
        t.pause_follow = false;
        let _ = append_line(&self.ledger_of(t), &json!({"type": "pause-start", "t": iso_now(), "why": why}));
        self.log(&format!("side {} {}: pause ({why})", SIDE_NAMES[t.slot], t.phase));
        self.cut(t, "pause");
    }

    /// Design 4.2: a pause stops the match clock for both sides. While one turn is paused (or being paused), every
    /// other running turn of the phase is paused too; when every paused turn is ready, they all resume together.
    fn pauses_together(&mut self, turns: &mut [Turn]) -> Result<(), String> {
        let pausing = |t: &Turn| t.paused.is_some() || t.cut.as_ref().is_some_and(Cut::stops_clock);
        if !turns.iter().any(|t| pausing(t) && !t.pause_follow) {
            // only followers are left paused (the pause that held them ended in a cut or a finish): they are ready
        } else {
            for t in turns.iter_mut() {
                if !t.done && t.paused.is_none() && t.cut.is_none() && t.child.is_some() {
                    let _ = append_line(&self.ledger_of(t), &json!({"type": "pause-start", "t": iso_now(), "why": "the other side's pause"}));
                    self.log(&format!("side {} {}: pause (the other side's pause: both clocks stop)", SIDE_NAMES[t.slot], t.phase));
                    t.pause_follow = true;
                    self.cut(t, "pause");
                }
            }
        }
        if !turns.iter().any(|t| t.paused.is_some()) || turns.iter().any(|t| t.cut.as_ref().is_some_and(Cut::stops_clock)) {
            return Ok(());
        }
        let now = now_unix();
        if !turns.iter().all(|t| t.paused.as_ref().is_none_or(|p| p.1.is_some_and(|at| now >= at))) {
            return Ok(());
        }
        for t in turns.iter_mut() {
            let Some((since, _, why)) = t.paused.take() else { continue };
            t.paused_s += since.elapsed().as_secs_f64();
            if why == "hold" {
                t.held_s += since.elapsed().as_secs_f64();
            }
            t.pause_follow = false;
            self.log(&format!("side {} {}: resumed after a pause ({why}, {:.1} s)", SIDE_NAMES[t.slot], t.phase, since.elapsed().as_secs_f64()));
            // a plan limit its lane wrote while it was being stopped was this pause's or hold's, not a new one
            self.sum_turn(t);
            t.plan_limit_seen = t.sum.plan_limits;
            // a turn held before its first launch starts with its own message
            if t.launches > 0 {
                t.prompt = std::fs::read_to_string(self.root.join("prompts/resume-pause.txt")).unwrap_or_default();
                t.resume = true;
            }
            self.launch(t)?;
        }
        Ok(())
    }

    /// A turn's lane has ended: the load check, and the retry when it fails (design 4.7).
    fn finish(&mut self, t: &mut Turn) -> Result<bool, String> {
        let refused_file = t.limits_hit.iter().find_map(|l| l.strip_prefix(HOST_FILE_REFUSED).map(String::from));
        if refused_file.is_some() && !matches!(t.ended.as_deref(), Some("void" | HOME_REFUSED | DISK_CAP)) {
            // the side's own failure, like a build with no tank.js: the match is unrated and the other side completed.
            // A turn that ended for the disk cap or a refused write into home/ keeps that reason: the refused hand-in is
            // the cut's own copy of a tank.js the side left as a link, and the first reason is the one that counts.
            t.ended = Some("bad-file".into());
        }
        let res = match &t.handed_in {
            _ if t.ended.as_deref() == Some(HOME_REFUSED) => (false, format!("the lane's write into home/ was refused: {}", t.sum.host_refused.last().map_or("", String::as_str))),
            _ if t.ended.as_deref() == Some(DISK_CAP) => (false, format!("the side went over its disk cap: {}", t.limits_hit.last().map_or("", String::as_str))),
            Some(f) if std::fs::read(f).ok().as_deref() == Some(&self.pack_tank[..]) => (false, "tank.js is still the pack's empty script".to_string()),
            Some(f) => self.load_check(f),
            None if t.too_big.is_some() => (false, format!("tank.js is {} bytes; the limit is {}", t.too_big.unwrap(), Limits::BB1.source_bytes)),
            None => (false, refused_file.as_deref().map_or("there is no tank.js".to_string(), |r| format!("tank.js was not taken: {r}"))),
        };
        self.log(&format!("side {} {}{}: ended ({}); load check {}", SIDE_NAMES[t.slot], t.phase, if t.kind == Kind::Retry { " retry" } else { "" }, t.ended.as_deref().unwrap_or("?"), if res.0 { "ok" } else { "FAILED" }));
        let row = self.write_row(t, &res);
        self.hook("event", &json!({"event": "phase-end", "match": self.id, "side": SIDE_NAMES[t.slot], "row": row}));
        match t.kind {
            Kind::Main => t.check = Some(res.clone()),
            Kind::Retry => t.retry_check = Some(res.clone()),
        }
        if res.0 {
            let f = t.handed_in.clone().unwrap();
            self.sides[t.slot].script = Some(f.to_string_lossy().to_string());
            t.done = true;
            return Ok(true);
        }
        let failed_hard = matches!(t.ended.as_deref(), Some("void" | HOME_REFUSED | DISK_CAP)) || refused_file.is_some();
        if t.kind == Kind::Main && !failed_hard && (t.handed_in.is_some() || t.too_big.is_some()) && t.refused.is_none() {
            // one retry: the fixed message, 5 minutes, the phase's money left
            let err = first_error(&res.1);
            let mut vals = deal_words(&self.deal);
            vals.push(("error", err));
            let prompt = fill(&std::fs::read_to_string(self.root.join("prompts/check-failed.txt")).unwrap_or_default(), &vals);
            let mut r = self.new_turn(t.slot, &t.phase.clone(), Kind::Retry, prompt, self.deal.retry_s, t.limit_usd);
            r.resume = true;
            r.voids = t.voids;
            // the retry reads the same ledger: the main turn's infra failures and plan limits were handled already
            r.infra_seen = t.sum.infra.len();
            r.plan_limit_seen = t.sum.plan_limits;
            r.check = t.check.clone();
            r.refused = t.refused.clone();
            *t = r;
            self.launch(t)?;
            return Ok(false);
        }
        t.done = true;
        Ok(true)
    }

    /// Writes the turn's check.txt and phase.json and adds its row to the side's phases (what result.json sums).
    fn write_row(&mut self, t: &Turn, res: &(bool, String)) -> Value {
        let _ = std::fs::write(t.dir.join("check.txt"), &res.1);
        let row = self.phase_row(t, res);
        self.sides[t.slot].phases.push(row.clone());
        let _ = std::fs::write(t.dir.join("phase.json"), serde_json::to_string_pretty(&row).unwrap() + "\n");
        row
    }

    fn phase_row(&self, t: &Turn, check: &(bool, String)) -> Value {
        let hand = t.handed_in.as_ref().and_then(|f| std::fs::read(f).ok());
        json!({
            "phase": t.phase,
            "turn": if t.kind == Kind::Retry { "retry" } else { "main" },
            "ended": t.ended,
            "time_s": (t.used_s * 10.0).round() / 10.0,
            "paused_s": (t.paused_s * 10.0).round() / 10.0,
            "held_s": (t.held_s * 10.0).round() / 10.0,
            "time_limit_s": t.limit_s,
            "money_limit_usd": t.limit_usd,
            "ledger": t.sum.json(),
            // how often the model's own harness compacted its conversation in this turn: Claude Code's from its output,
            // Codex's from the ledger (the proxy marks its compaction request); the neutral harness trims instead, and its
            // trims are in the ledger's sum
            "compactions": std::fs::read(t.dir.join("lane.out")).map_or(0, |o| crate::diag::compactions(&String::from_utf8_lossy(&o))) + t.sum.compactions,
            "limits_hit": t.limits_hit,
            // A limit is a threshold the runner checks while the turn runs, not a ceiling: the lane gets `grace_s` after
            // the cut, and a request that was already running is charged when it ends. This is how far past each limit
            // the turn ended (0 when it stayed under).
            "over": {
                "time_s": ((t.used_s - t.limit_s).max(0.0) * 10.0).round() / 10.0,
                "usd": ((t.sum.spent() - t.limit_usd).max(0.0) * 1e4).round() / 1e4,
            },
            "launches": t.launches,
            "voids": t.voids,
            "refused": t.refused,
            "handed_in": t.handed_in.as_ref().map(|f| self.rel(f)),
            "script_sha256": hand.as_ref().map(|b| sha_hex(b)),
            "check": {"ok": check.0, "first_error": if check.0 { Value::Null } else { first_error(&check.1).into() }},
            "started": t.started_unix,
        })
    }

    /// `arena check` on a hand-in, in a child process at nice 19 (the same check as the model's tool).
    fn load_check(&mut self, f: &Path) -> (bool, String) {
        let mut c = Command::new("nice");
        c.args(["-n", "19"]).arg(&self.exe).args(["arena", "check", "--script"]).arg(f);
        self.clean_env(&mut c, &[]);
        match c.output() {
            Ok(o) => (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))),
            Err(e) => (false, format!("the check didn't run: {e}")),
        }
    }

    /// Runs the turns of one phase for every model side, at the same time, until all are done. However the phase ends
    /// early, a stop or an error of the runner's own (a launch that fails while the other side's lane runs, a write that
    /// fails), no lane is left running: the lanes are cut and reaped before the error goes up.
    fn run_turns(&mut self, mut turns: Vec<Turn>) -> Result<Vec<Turn>, String> {
        match self.drive_turns(&mut turns) {
            Ok(()) => Ok(turns),
            Err(e) => {
                if stop_asked().is_none_or(|sig| e != stop_error(sig)) {
                    self.log(&format!("the runner failed: {e}: cutting every running lane"));
                    self.reap_turns(&mut turns, "error");
                } else {
                    self.reap_turns(&mut turns, "stop");
                }
                Err(e)
            }
        }
    }

    fn drive_turns(&mut self, turns: &mut [Turn]) -> Result<(), String> {
        // a cap of the host's that is already due holds the phase before any lane starts
        self.meter(turns, true)?;
        for t in turns.iter_mut() {
            if stop_asked().is_none() && t.paused.is_none() {
                self.launch(t)?;
            }
        }
        self.meter_at = Instant::now();
        loop {
            if let Some(sig) = stop_asked() {
                self.note_stop(turns, sig);
                return Err(stop_error(sig));
            }
            let mut all = true;
            for t in turns.iter_mut() {
                if !self.poll(t)? {
                    all = false;
                }
            }
            if all {
                return Ok(());
            }
            if let Some((why, reset)) = self.lane_hold.take() {
                if self.held.is_none() {
                    self.hold(turns, &why);
                    if let Some(h) = &mut self.held {
                        h.until = Some(reset.unwrap_or(h.since_unix + LANE_HOLD_RETRY_S));
                    }
                }
            }
            self.meter(turns, false)?;
            self.pauses_together(turns)?;
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The match was stopped (a signal to the runner): where it stopped and what each side's lane was doing, for
    /// result.json's `stopped`. The lanes are cut by `reap_turns`.
    fn note_stop(&mut self, turns: &[Turn], sig: &str) {
        self.log(&format!("{sig} to the runner: the match stops; cutting every running lane"));
        let phase = turns.first().map_or(format!("break-{}", self.phase_no), |t| t.phase.clone());
        let mut lanes = self.lanes_idle();
        for t in turns.iter() {
            lanes[t.slot] = match () {
                _ if t.child.is_some() => "cut",
                _ if t.done || t.ended.is_some() => "finished",
                _ if t.paused.is_some() => "paused",
                _ => "not started",
            };
        }
        self.stopped_in = Some((phase, lanes));
    }

    /// The phase ends early (`why`: stop or error): every running lane is cut as a void cuts it (SIGINT, its process
    /// group killed after `grace_s`), and the runner waits until each has exited. Then the group is killed once more, for
    /// a process the lane left behind when it exited. The turns are not finished: the match is void.
    fn reap_turns(&mut self, turns: &mut [Turn], why: &str) {
        let at = Instant::now();
        let mut groups = vec![];
        for t in turns.iter_mut() {
            let Some(pid) = t.child.as_ref().map(Child::id) else { continue };
            groups.push(pid);
            if t.cut.is_none() {
                Self::signal(pid, "INT", false);
                self.log(&format!("side {} {}: cut ({why}): SIGINT to the lane", SIDE_NAMES[t.slot], t.phase));
            }
        }
        let mut killed = false;
        loop {
            let mut running = false;
            for t in turns.iter_mut() {
                let Some(c) = t.child.as_mut() else { continue };
                match c.try_wait() {
                    Ok(None) => running = true,
                    st => {
                        let code = st.ok().flatten().map(|s| s.code().unwrap_or(128)).unwrap_or(128);
                        let cut = t.cut.take();
                        stop_clock(t, cut.as_ref());
                        t.child = None;
                        self.log(&format!("side {} {}: lane exited {code} after the cut ({why})", SIDE_NAMES[t.slot], t.phase));
                    }
                }
            }
            if !running {
                break;
            }
            let waited = at.elapsed().as_secs_f64();
            if !killed && waited >= self.deal.grace_s {
                killed = true;
                for &pid in &groups {
                    Self::signal(pid, "KILL", true);
                }
                self.log(&format!("killed the lanes' process groups after {} s", self.deal.grace_s));
            } else if killed && waited >= self.deal.grace_s + 30.0 {
                // a process that SIGKILL doesn't end (stuck in the kernel): say so rather than wait forever
                for t in turns.iter() {
                    if let Some(c) = &t.child {
                        self.log(&format!("side {} {}: the lane (pid {}) has not exited 30 s after SIGKILL", SIDE_NAMES[t.slot], t.phase, c.id()));
                    }
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for &pid in &groups {
            Self::signal(pid, "KILL", true);
        }
        self.close_turns(turns, if why == "stop" { "stopped" } else { "runner-error" });
    }

    /// The turns the phase ended on, cut short: each gets its row, `ended` as given, with the money its ledger holds now
    /// and the time its lane ran, so the match's cost and time, and the season's API credit, count it. A turn that
    /// finished has its row already, and one whose lane never started spent nothing.
    fn close_turns(&mut self, turns: &mut [Turn], ended: &str) {
        for t in turns.iter_mut().filter(|t| !t.done && t.launches > 0) {
            // a lane that would not exit (reap_turns said so): its clock runs to now
            stop_clock(t, None);
            if let Some((since, _, why)) = t.paused.take() {
                t.paused_s += since.elapsed().as_secs_f64();
                if why == "hold" {
                    t.held_s += since.elapsed().as_secs_f64();
                }
            }
            self.sum_turn(t);
            t.ended = Some(ended.into());
            let res = (false, format!("the turn was cut short ({ended}) before its lane ended it"));
            self.log(&format!("side {} {}{}: ended ({ended}) after {:.1} s and ${:.4}", SIDE_NAMES[t.slot], t.phase, if t.kind == Kind::Retry { " retry" } else { "" }, t.used_s, t.sum.spent()));
            self.write_row(t, &res);
        }
    }

    /// What each side's lane is doing between phases (no turn runs): `house bot` for a house side, else `not running`.
    fn lanes_idle(&self) -> [&'static str; 2] {
        [0, 1].map(|i| if self.sides[i].lane.is_none() { "house bot" } else { "not running" })
    }

    /// A stop seen between phases (in the battles): no lane runs, so there is nothing to cut. The match stops `phase`.
    fn stop_between(&mut self, sig: &str, phase: String, words: &str) -> String {
        self.log(&format!("{sig} to the runner: the match stops {words}"));
        self.stopped_in = Some((phase, self.lanes_idle()));
        stop_error(sig)
    }

    /// The hook's meter, for plan lanes (a host's usage meter and nightly cap). `hold` (or `cap`, its old name) holds
    /// the match (see `hold`); `pause` pauses the metered turns until the hook says `ok` (pauses_together then pauses
    /// the other side too). While the match is held, the hook is asked `hold` instead. `now` asks at once.
    fn meter(&mut self, turns: &mut [Turn], now: bool) -> Result<(), String> {
        // a hold from a lane is checked with no hook too (it then waits for the window's reset)
        if self.held.is_some() {
            return self.hold_check(turns);
        }
        if self.hook.is_none() {
            return Ok(());
        }
        if !now && self.meter_at.elapsed().as_secs_f64() < self.deal.meter_every_s {
            return Ok(());
        }
        let plan: Vec<usize> = (0..turns.len()).filter(|&i| !turns[i].done && self.sides[turns[i].slot].lane.as_ref().is_some_and(Lane::plan)).collect();
        if plan.is_empty() {
            return Ok(());
        }
        self.meter_at = Instant::now();
        // while paused: since when, and the plan's own reset time when its proxy saw one (a 429's reset header)
        let since = plan.iter().filter_map(|&i| turns[i].paused.as_ref().map(|p| now_unix() - p.0.elapsed().as_secs_f64())).reduce(f64::min);
        let reset = plan.iter().filter(|&&i| turns[i].paused.is_some()).filter_map(|&i| turns[i].sum.plan_limit.as_ref().and_then(|p| p["reset_unix"].as_f64())).reduce(f64::max);
        let ans = self.hook("meter", &json!({"match": self.id, "paused": since.is_some(), "paused_since_unix": since, "reset_unix": reset}));
        let Some(ans) = ans else { return Ok(()) };
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(self.out.join("meter.jsonl")).and_then(|mut f| writeln!(f, "{}", json!({"t": iso_now(), "answer": ans})));
        if let Some(why) = ans["hold"].as_str().or(ans["cap"].as_str()) {
            self.hold(turns, why);
            return Ok(());
        }
        if ans["pause"].is_string() && plan.iter().any(|&i| turns[i].paused.is_none() && turns[i].cut.is_none()) {
            self.pauses += 1;
        }
        for i in plan {
            let t = &mut turns[i];
            if let Some(why) = ans["pause"].as_str() {
                if t.paused.is_none() && t.cut.is_none() {
                    let why = why.to_string();
                    self.pause(t, &why);
                }
            } else if ans["ok"].as_bool() == Some(true) {
                if let Some(p) = &mut t.paused {
                    p.1 = Some(now_unix());
                }
            }
        }
        Ok(())
    }

    /// Holds the match: a cap of the host's fired (a plan's night window, its nightly share). By the limits rule
    /// (design 5.6), our limits are not the model's, so no side is cut. Every turn of the phase stops (a running one gets
    /// SIGINT, one not yet started waits), both clocks stop, and all go on together when the hold ends (`hold_check`).
    /// A hold is not a pause of the deal's `max_pauses`.
    fn hold(&mut self, turns: &mut [Turn], why: &str) {
        let phase = turns.first().map(|t| t.phase.clone()).unwrap_or_default();
        self.log(&format!("hold ({why}): the match waits, both clocks stopped"));
        for t in turns.iter_mut() {
            if t.done {
                continue;
            }
            if let Some(p) = &mut t.paused {
                p.1 = None;
                p.2 = "hold".into();
                continue;
            }
            if t.child.is_none() {
                t.paused = Some((Instant::now(), None, "hold".into()));
                continue;
            }
            let _ = append_line(&self.ledger_of(t), &json!({"type": "pause-start", "t": iso_now(), "why": format!("hold: {why}")}));
            // a pause being stopped becomes a hold when its lane exits (poll); a cut of the turn's own goes on
            if t.cut.is_none() {
                self.log(&format!("side {} {}: pause (hold: both clocks stop)", SIDE_NAMES[t.slot], t.phase));
                self.cut(t, "hold");
            }
        }
        self.held = Some(Hold { since: Instant::now(), since_unix: now_unix(), from: iso_now(), why: why.into(), phase, next_ask: Instant::now(), until: None });
    }

    /// While held: once every held lane has stopped, asks the hook `hold` (every `retry_s` it gives). `wait` keeps
    /// the hold; any other answer (or none) ends it, and pauses_together launches every turn again together. Past the
    /// deal's `hold_max_s` the match is void (our side failed).
    fn hold_check(&mut self, turns: &mut [Turn]) -> Result<(), String> {
        let Some(h) = &self.held else { return Ok(()) };
        if Instant::now() < h.next_ask || turns.iter().any(|t| t.cut.as_ref().is_some_and(Cut::stops_clock)) {
            return Ok(());
        }
        if h.since.elapsed().as_secs_f64() > self.deal.hold_max_s {
            return Err(format!("the match was held longer than the deal's hold_max_s ({} s): {}", self.deal.hold_max_s, h.why));
        }
        let input = json!({"match": self.id, "phase": h.phase, "why": h.why, "held_since_unix": h.since_unix, "left_s": self.left_s(turns).round(), "lane": h.until.is_some(), "until_unix": h.until});
        let until = h.until;
        let mut ans = self.hook("hold", &input);
        // a lane's hold with no hook answer waits for the window's reset (or LANE_HOLD_RETRY_S), then tries again
        if let (None, Some(u)) = (&ans, until) {
            if now_unix() < u {
                ans = Some(json!({"wait": "the plan's usage window is empty (no hook to read its meter)", "retry_s": (u - now_unix()).clamp(1.0, 60.0)}));
            }
        }
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(self.out.join("meter.jsonl")).and_then(|mut f| writeln!(f, "{}", json!({"t": iso_now(), "event": "hold", "answer": ans})));
        if let Some(a) = ans.as_ref().filter(|a| a["wait"].is_string()) {
            let retry = a["retry_s"].as_f64().unwrap_or(60.0).max(1.0);
            let why = a["wait"].as_str().unwrap_or("").to_string();
            self.log(&format!("held: {why} (asking again in {retry} s)"));
            if let Some(h) = &mut self.held {
                h.next_ask = Instant::now() + Duration::from_secs_f64(retry);
            }
            return Ok(());
        }
        let h = self.held.take().unwrap();
        let s = h.since.elapsed().as_secs_f64();
        self.log(&format!("hold over after {}: the match goes on", span(s)));
        let mut slots = vec![];
        for t in turns.iter_mut() {
            if let Some(p) = &mut t.paused {
                if p.2 == "hold" {
                    p.1 = Some(now_unix());
                    slots.push(t.slot);
                }
            }
        }
        for i in slots {
            self.sides[i].flags.push(format!("{}: held {} by our cap ({})", h.phase, span(s), h.why));
        }
        self.holds.push(json!({"phase": h.phase, "why": h.why, "from": h.from, "to": iso_now(), "s": (s * 10.0).round() / 10.0}));
        self.meter_at = Instant::now();
        Ok(())
    }

    /// The longest the match can still run: the phase's time left and a retry, the breaks after it, and the rounds.
    fn left_s(&self, turns: &[Turn]) -> f64 {
        let phase = turns.iter().filter(|t| !t.done).map(|t| (t.limit_s - self.running_s(t)).max(0.0)).fold(0.0, f64::max) + self.deal.retry_s;
        let breaks = self.deal.rounds.saturating_sub(1).saturating_sub(self.phase_no) as f64;
        let rounds = self.deal.rounds.saturating_sub(self.phase_no) as f64;
        phase + breaks * (self.deal.brk.0 + self.deal.retry_s) + rounds * self.deal.battles as f64 * 60.0
    }

    // ---- rounds ------------------------------------------------------------------------------------------------

    /// Plays round k on its map: each of the deal's battles by a child process at nice 19, which writes the neutral
    /// record to `rounds/k/b/` and both sides' views, with the map seed left out of the views (design 3.3). Every
    /// battle has the same map, sides and scripts; only the battle seed differs. Then the round's own summary.json
    /// and summary.md (`rounds/k/`), and each model side's copy: `work/rounds/k/b/` (its view of battle b) and
    /// `work/rounds/k/summary.md` and `summary.json` (the round from its side). Returns the round's neutral summary.
    fn play_round(&mut self, k: u32, map_seed: u64, seed: u64, score: [u32; 2]) -> Result<(Value, [usize; 2]), String> {
        if let Some(sig) = stop_asked() {
            return Err(self.stop_between(sig, format!("round-{k}"), &format!("before round {k}")));
        }
        // side A is west in rounds 1, 3, 5 (design 3.4)
        let west = if k % 2 == 1 { 0 } else { 1 };
        let order = [west, 1 - west];
        let spec = |i: usize| self.sides[i].script.clone().ok_or(format!("side {} has no script", SIDE_NAMES[i]));
        let (w, e) = (spec(order[0])?, spec(order[1])?);
        let dir = self.out.join("rounds").join(k.to_string());
        let n = self.deal.battles;
        let mut battles = vec![];
        for b in 1..=n {
            let bdir = dir.join(b.to_string());
            let bseed = battle_seed(seed, k, b);
            let mut c = Command::new("nice");
            c.args(["-n", "19"]).arg(&self.exe).args(["battle", "--west", &w, "--east", &e]);
            c.args(["--seed", &bseed.to_string(), "--map-seed", &map_seed.to_string(), "--round", &k.to_string()]);
            c.args(["--score", &format!("{},{}", score[order[0]], score[order[1]]), "--rounds", &self.deal.rounds.to_string()]);
            if n > 1 {
                c.args(["--battle", &b.to_string(), "--battles", &n.to_string()]);
            }
            c.args(["--sides", "--secret-map", "--out"]).arg(&bdir);
            self.clean_env(&mut c, &[]);
            let o = c.output().map_err(|e| e.to_string())?;
            if !o.status.success() {
                // a signal to the whole job reaches the battle child as well as the runner: the child's death is the
                // stop, not a failure of the battle. The runner's own handler may run a moment after the child's exit.
                let mut sig = stop_asked();
                for _ in 0..25 {
                    if sig.is_some() || std::os::unix::process::ExitStatusExt::signal(&o.status).is_none() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    sig = stop_asked();
                }
                if let Some(sig) = sig {
                    return Err(self.stop_between(sig, format!("round-{k}"), &format!("during round {k}'s battles (battle {b} was cut: round {k} is not on the record)")));
                }
                return Err(format!("round {k} battle {b} didn't play: {}", String::from_utf8_lossy(&o.stderr)));
            }
            let s: Value = serde_json::from_str(&std::fs::read_to_string(bdir.join("summary.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let bw = s["result"]["winner"].as_str().map(|x| SIDE_NAMES[if x == "west" { order[0] } else { order[1] }]);
            self.log(&format!("round {k} battle {b}: {} ({}, {} ticks)", bw.map(|x| format!("side {x} won")).unwrap_or("a draw".into()), s["result"]["how"].as_str().unwrap_or(""), s["result"]["ticks"]));
            battles.push(s);
        }
        let round = round_summary(k, self.deal.rounds, [score[order[0]], score[order[1]]], &battles);
        std::fs::write(dir.join("summary.json"), serde_json::to_string_pretty(&round).unwrap() + "\n").map_err(|e| e.to_string())?;
        std::fs::write(dir.join("summary.md"), round_md(&round, None)).map_err(|e| e.to_string())?;
        // each model side's own view into its workspace, and its own script as scripts/round-k.js (design 4.4). A write
        // that what the side left in its work/ refused is the side's failure: it plays on with no script.
        // Any other failed write is ours, and stops the match.
        for (slot, &i) in order.iter().enumerate() {
            if self.sides[i].lane.is_none() || self.sides[i].write_refused.is_some() {
                continue;
            }
            if let Err(e) = self.deliver(k, &dir, &round, slot, i) {
                // a write that failed while the side is over its disk cap (a disk it filled) is the side's own failure
                if let Some(what) = self.over_disk(i) {
                    let later = if k < self.deal.rounds { format!("; rounds {} to {} are played with no script for it, and it has no more breaks", k + 1, self.deal.rounds) } else { String::new() };
                    self.log(&format!("side {}: round {k}'s records were not delivered ({e}): {what}{later}", SIDE_NAMES[i]));
                    self.free_disk(i);
                    let s = &mut self.sides[i];
                    s.flags.push(format!("round {k}: records not delivered (the side's own failure): {what}{later}"));
                    s.write_refused = Some(k);
                    s.label = Some(DISK_CAP.into());
                    continue;
                }
                if !hostfile::is_refusal(&e) {
                    return Err(e);
                }
                let who = SIDE_NAMES[i];
                let later = if k < self.deal.rounds { format!("; rounds {} to {} are played with no script for it, and it has no more breaks", k + 1, self.deal.rounds) } else { String::new() };
                self.log(&format!("side {who}: round {k}'s records were refused: {e}{later}"));
                self.sides[i].flags.push(format!("round {k}: records not delivered (the side's own failure): {e}{later}"));
                self.sides[i].write_refused = Some(k);
            }
        }
        for &i in &order {
            let s = self.sides[i].script.clone().unwrap();
            let sha = match &self.sides[i].spec {
                SideSpec::House(_) => std::fs::read(dir.join("1").join("scripts").join(format!("{}.js", crate::engine::SIDES[order.iter().position(|&x| x == i).unwrap()]))).map(|b| sha_hex(&b)).unwrap_or_default(),
                _ => std::fs::read(&s).map(|b| sha_hex(&b)).unwrap_or_default(),
            };
            let from = if self.sides[i].lane.is_some() { self.rel(Path::new(&s)) } else { format!("house:{s}") };
            self.sides[i].scripts.push(json!({"round": k, "script": from, "sha256": sha}));
        }
        for &i in &order {
            if self.sides[i].write_refused == Some(k) {
                self.no_script(i)?;
            }
        }
        Ok((round, order))
    }

    /// A side whose host write was refused plays the pack's empty script from the next round on: its no-script rounds.
    fn no_script(&mut self, i: usize) -> Result<(), String> {
        let f = self.sides[i].dir.join("handed-in").join("no-script.js");
        std::fs::create_dir_all(f.parent().unwrap()).and_then(|_| std::fs::write(&f, &self.pack_tank)).map_err(|e| format!("{}: {e}", f.display()))?;
        self.sides[i].script = Some(f.to_string_lossy().to_string());
        Ok(())
    }

    /// Writes round k's records and the side's script of the round into side `i`'s `work/` (`slot`: its tank in the round).
    fn deliver(&self, k: u32, dir: &Path, round: &Value, slot: usize, i: usize) -> Result<(), String> {
        let (side, who) = (&self.sides[i].dir, SIDE_NAMES[i]);
        let rec = |e: String| format!("round {k}: side {who}'s records: {e}");
        hostfile::make_dirs(side, format!("work/rounds/{k}")).map_err(rec)?;
        for b in 1..=self.deal.battles {
            hostfile::copy_tree_into(&dir.join(b.to_string()).join(crate::engine::SIDES[slot]), side, format!("work/rounds/{k}/{b}")).map_err(rec)?;
        }
        let mine = round_view(round, slot);
        hostfile::write_host_file(side, &format!("work/rounds/{k}/summary.json"), serde_json::to_string_pretty(&mine).unwrap() + "\n").map_err(rec)?;
        hostfile::write_host_file(side, &format!("work/rounds/{k}/summary.md"), round_md(round, Some(slot))).map_err(rec)?;
        hostfile::copy_into(Path::new(self.sides[i].script.as_ref().unwrap()), side, format!("work/scripts/round-{k}.js")).map_err(|e| format!("round {k}: side {who}'s script: {e}"))
    }

    // ---- the match ---------------------------------------------------------------------------------------------

    pub fn run(&mut self, opts: &Opts) -> Result<Value, String> {
        let seed = opts.seed.unwrap_or_else(random_u64);
        let maps: Vec<u64> = match &opts.maps {
            Some(m) => m.clone(),
            None => (0..self.deal.rounds).map(|k| crate::rng::derive(seed, &format!("map-{}", k + 1))).collect(),
        };
        if maps.len() < self.deal.rounds as usize {
            return Err(format!("{} maps for {} rounds", maps.len(), self.deal.rounds));
        }
        // a stop (SIGINT, SIGTERM, SIGHUP) from here on cuts every lane and waits for it, as a void does
        catch_stop_signals();
        // the hook may hold the start (a quiet machine, a plan's night window)
        loop {
            if let Some(sig) = stop_asked() {
                let e = format!("stopped: {sig} to the runner before the match started");
                self.log(&e);
                return Err(e);
            }
            let sides: Vec<Value> = self.sides.iter().map(|s| {
                let mut j = s.spec_json(false);
                j["metered"] = json!(s.lane.as_ref().is_some_and(Lane::plan));
                j
            }).collect();
            let ans = self.hook("precheck", &json!({"match": self.id, "sides": sides, "deal": self.deal.raw}));
            match ans {
                Some(a) if a["refuse"].is_string() => return Err(format!("the hook refused the match: {}", a["refuse"].as_str().unwrap())),
                Some(a) if a["wait"].is_string() => {
                    let why = a["wait"].as_str().unwrap().to_string();
                    if !opts.wait {
                        return Err(format!("not now: {why} (--wait waits)"));
                    }
                    self.log(&format!("waiting: {why}"));
                    let until = Instant::now() + Duration::from_secs_f64(a["retry_s"].as_f64().unwrap_or(60.0));
                    while Instant::now() < until && stop_asked().is_none() {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
                _ => break,
            }
        }
        self.log(&format!("match {}: {} against {}", self.id, describe(&opts.sides[0]), describe(&opts.sides[1])));
        let r = self.set_up(&maps, seed).and_then(|_| self.play(&maps, seed));
        self.stop_arenas();
        let result = match r {
            Ok(v) => v,
            Err(e) => {
                let stopped = stop_asked().filter(|sig| e == stop_error(sig));
                self.log(&match stopped {
                    Some(_) => format!("match {}: void — {e}", self.id),
                    None => format!("the runner failed: {e}"),
                });
                // the rounds played before the error and their score stay on the record
                let mut v = self.result(&self.rounds, self.score, Some(&e));
                v["canary"] = json!(crate::record::CANARY);
                if let Some(sig) = stopped {
                    // the folder says it was stopped, by whom it can't know: the signal and the time
                    // and where the match was: the phase, and each side's lane then (cut, finished, paused, …)
                    let (phase, lanes) = self.stopped_in.clone().unwrap_or_default();
                    v["stopped"] = json!({"signal": sig, "at": iso_now(), "phase": phase, "sides": {"A": lanes[0], "B": lanes[1]}});
                }
                std::fs::write(self.out.join("result.json"), serde_json::to_string_pretty(&v).unwrap() + "\n").map_err(|e| e.to_string())?;
                if stopped.is_some() {
                    std::fs::write(self.out.join("summary.md"), summary_md(&v)).map_err(|e| e.to_string())?;
                }
                self.write_sheet();
                return Err(e);
            }
        };
        self.write_sheet();
        Ok(result)
    }

    /// The match's stat sheet (src/sheet.rs), made from its records: `sheet.html` and `sheet.json` beside result.json,
    /// and `<id>-sheet.html` and `<id>-sheet.json` in the settings' `views` folder (where the replay page goes, and
    /// links to it). A sheet that can't be made is logged and never changes the match's result.
    fn write_sheet(&mut self) {
        match crate::sheet::write_in_folder(&self.out) {
            Ok(()) => self.log("stat sheet: sheet.html and sheet.json written"),
            Err(e) => return self.log(&format!("stat sheet: not written: {e}")),
        }
        if let Some(views) = self.cfg.path("/views") {
            match crate::sheet::write(&self.out, &views) {
                Ok((html, _)) => self.log(&format!("stat sheet: {}", html.display())),
                Err(e) => self.log(&format!("stat sheet: not written to the views folder: {e}")),
            }
        }
    }

    fn play(&mut self, maps: &[u64], seed: u64) -> Result<Value, String> {
        for i in 0..2 {
            if let SideSpec::House(b) = &self.sides[i].spec {
                self.sides[i].script = Some(b.clone());
                self.sides[i].label = Some("house".into());
            }
        }
        let task = fill(&std::fs::read_to_string(self.root.join("pack/TASK.md")).map_err(|e| e.to_string())?, &deal_words(&self.deal));
        let first = std::fs::read_to_string(self.root.join("prompts/first.txt")).map_err(|e| e.to_string())?;
        // the build
        self.phase_no = 0;
        let mut turns = vec![];
        for i in 0..2 {
            if self.sides[i].lane.is_some() {
                let p = fill(&first, &[("match", self.id.clone()), ("side", SIDE_NAMES[i].into())]) + &task;
                turns.push(self.new_turn(i, "build", Kind::Main, p, self.deal.build.0, self.deal.build.1));
            }
        }
        let turns = self.run_turns(turns)?;
        for t in &turns {
            let s = &mut self.sides[t.slot];
            if s.script.is_none() {
                s.label = Some(match () {
                    _ if t.ended.as_deref() == Some("void") => "void",
                    _ if t.refused.is_some() => "refused",
                    _ if t.ended.as_deref() == Some("stall") => "stalled",
                    _ => "no-script",
                }.into());
            }
            for l in &t.limits_hit {
                s.flags.push(format!("build: {l}"));
            }
        }
        if self.sides.iter().any(|s| s.script.is_none()) {
            // A side that handed in a playable script did its part: it completed, and the match is unrated because
            // of the other side. Without a label it would read as `void`, an infrastructure fault that voids the match.
            let other_failed = self.sides.iter().any(|s| s.script.is_none() && s.label.as_deref() != Some("void"));
            for s in self.sides.iter_mut().filter(|s| s.script.is_some() && s.label.is_none()) {
                s.label = Some("completed".into());
                if other_failed {
                    s.flags.push("not played: the other side had no playable script".into());
                }
            }
            let v = self.result(&[], [0, 0], None);
            return self.write_result(v);
        }
        let break_t = std::fs::read_to_string(self.root.join("prompts/break.txt")).map_err(|e| e.to_string())?;
        let kept_t = std::fs::read_to_string(self.root.join("prompts/kept-previous.txt")).map_err(|e| e.to_string())?;
        for k in 1..=self.deal.rounds {
            let (summary, order) = self.play_round(k, maps[k as usize - 1], seed, self.score)?;
            let winner = summary["result"]["winner"].as_str().map(|w| if w == "west" { order[0] } else { order[1] });
            if let Some(w) = winner {
                self.score[w] += 1;
            }
            let ab = |v: &Value| json!({SIDE_NAMES[order[0]]: v["west"], SIDE_NAMES[order[1]]: v["east"]});
            let r = &summary["result"];
            self.log(&format!(
                "round {k}: {} (west {}, map {}, points A {} B {})",
                winner.map(|w| format!("side {} won", SIDE_NAMES[w])).unwrap_or("a draw".into()),
                SIDE_NAMES[order[0]],
                k,
                ab(&r["points"])["A"].as_str().unwrap_or(""),
                ab(&r["points"])["B"].as_str().unwrap_or("")
            ));
            self.rounds.push(round_entry(k, order, &summary));
            // a stop in the battles of round k: the round is played and kept; the break doesn't start. The last round
            // too: a match a stop reached before it ended is stopped (void, not rated), whatever the round count says.
            if let Some(sig) = stop_asked() {
                let words = if k == self.deal.rounds { format!("after round {k}, the last: the match is stopped, not rated") } else { format!("after round {k}, before break {k}") };
                return Err(self.stop_between(sig, format!("round-{k}"), &words));
            }
            if k == self.deal.rounds {
                break;
            }
            // the break after round k
            let next_west = if (k + 1) % 2 == 1 { 0 } else { 1 };
            let mut turns = vec![];
            for i in 0..2 {
                if self.sides[i].lane.is_none() || self.sides[i].write_refused.is_some() {
                    continue;
                }
                let slot = order.iter().position(|&x| x == i).unwrap();
                let mut p = String::new();
                if let Some(r) = self.sides[i].kept_previous.take() {
                    p += &fill(&kept_t, &[("round", r.to_string())]);
                }
                p += &fill(
                    &break_t,
                    &[
                        ("round", k.to_string()),
                        ("result", round_sentence(&summary, slot)),
                        ("me", self.score[i].to_string()),
                        ("enemy", self.score[1 - i].to_string()),
                        ("next", (k + 1).to_string()),
                        ("next_side", if next_west == i { "west".into() } else { "east".into() }),
                        ("minutes", format!("{}", (self.deal.brk.0 / 60.0 * 10.0).round() / 10.0)),
                        ("usd", usd_words(self.deal.brk.1)),
                    ],
                );
                turns.push(self.new_turn(i, &format!("break-{k}"), Kind::Main, p, self.deal.brk.0, self.deal.brk.1));
            }
            let before: Vec<Option<String>> = self.sides.iter().map(|s| s.script.clone()).collect();
            self.phase_no = k;
            let turns = self.run_turns(turns)?;
            let mut void = false;
            for t in &turns {
                if matches!(t.ended.as_deref(), Some(HOME_REFUSED | DISK_CAP)) {
                    // the side's own failure, as a round's refused records: the match goes on and stays rated
                    self.no_script(t.slot)?;
                    self.sides[t.slot].write_refused = Some(k);
                    let later = format!("rounds {} to {} are played with no script for it, and it has no more breaks", k + 1, self.deal.rounds);
                    let why = if t.ended.as_deref() == Some(DISK_CAP) { "it went over its disk cap" } else { "its lane's write into home/ was refused" };
                    self.log(&format!("side {}: break-{k}: {why} (the side's own failure); {later}", SIDE_NAMES[t.slot]));
                    let s = &mut self.sides[t.slot];
                    if t.ended.as_deref() == Some(DISK_CAP) {
                        s.label = Some(DISK_CAP.into());
                    }
                    for l in &t.limits_hit {
                        s.flags.push(format!("break-{k}: {l}; {later}"));
                    }
                    continue;
                }
                let s = &mut self.sides[t.slot];
                let passed = t.check.as_ref().is_some_and(|c| c.0) || t.retry_check.as_ref().is_some_and(|c| c.0);
                if t.ended.as_deref() == Some("void") {
                    // our side failed past its resumes: the match is void (design 5.5) and stops here, with its rounds
                    s.label = Some("void".into());
                    s.flags.push(format!("break-{k}: our side failed past its resumes: the match is void, and rounds {} to {} were not played", k + 1, self.deal.rounds));
                    void = true;
                } else if !passed {
                    // the previous script plays; the model is told at the next break (design 4.7)
                    s.script = before[t.slot].clone();
                    s.kept_previous = Some(k + 1);
                    s.flags.push(format!("break-{k}: kept the previous script ({})", if t.retry_check.is_some() { "the hand-in failed the check twice".to_string() } else { t.ended.clone().unwrap_or_default() }));
                }
                for l in &t.limits_hit {
                    s.flags.push(format!("break-{k}: {l}"));
                }
                // the note is kept as written; one over the task's cap is flagged (pack/TASK.md item 6)
                if t.kind == Kind::Main {
                    if let Some(n) = crate::breaks::note_over_cap(&s.dir, k) {
                        s.flags.push(format!("break-{k}: the note is over {} words ({n})", crate::breaks::NOTE_WORDS_MAX));
                    }
                }
            }
            if void {
                self.log(&format!("break-{k}: our side failed past its resumes: the match is void and stops"));
                break;
            }
        }
        for s in &mut self.sides {
            if s.label.is_none() {
                // a side whose records (or its lane's write into home/) were refused played its later rounds with no
                // script: it failed, so it is left out of the means (design 5.5), and the match stays rated
                s.label = Some(if s.write_refused.is_some() { "records-refused" } else { "completed" }.into());
            }
        }
        let v = self.result(&self.rounds, self.score, None);
        self.write_result(v)
    }

    fn write_result(&mut self, v: Value) -> Result<Value, String> {
        let mut v = v;
        v["canary"] = json!(crate::record::CANARY);
        std::fs::write(self.out.join("result.json"), serde_json::to_string_pretty(&v).unwrap() + "\n").map_err(|e| e.to_string())?;
        std::fs::write(self.out.join("summary.md"), summary_md(&v)).map_err(|e| e.to_string())?;
        self.hook("event", &json!({"event": "match-end", "match": self.id, "result": v}));
        self.log(&format!("match {}: {} — {}", self.id, v["label"].as_str().unwrap_or(""), v["score_line"].as_str().unwrap_or("")));
        Ok(v)
    }

    /// The real charge of a side on a plan with a usage window (design 5.3): its share of the window, from the meter
    /// readings its lane wrote before and after each turn (`meter` ledger lines: `used_pct` and the window's
    /// `window_end`). The match's use is the rise of the used percentage between readings in time order (a reading in
    /// a new window counts what that window had used so far). Both sides' turns run at once on the same window, so the
    /// use is split between the metered sides by their output tokens times the lane's `window_weight` for the model (how
    /// much of the window one output token of it takes, relative; measured). None for a side with no readings.
    fn window_shares(&self) -> Vec<Value> {
        let mut readings: Vec<(String, f64, Value)> = vec![];
        let mut weights = vec![0.0; self.sides.len()];
        for (i, s) in self.sides.iter().enumerate() {
            let mut last: BTreeMap<String, &Value> = BTreeMap::new();
            for p in &s.phases {
                last.insert(p["phase"].as_str().unwrap_or("").into(), p);
                for m in p["ledger"]["meters"].as_array().into_iter().flatten() {
                    if let (Some(t), Some(u)) = (m["t"].as_str(), m["used_pct"].as_f64()) {
                        readings.push((t.into(), u, m["window_end"].clone()));
                    }
                }
            }
            let out: f64 = last.values().map(|p| p["ledger"]["tokens"]["output"].as_f64().unwrap_or(0.0)).sum();
            let model = match &s.spec {
                SideSpec::Lane { model, .. } => model.clone(),
                _ => String::new(),
            };
            let w = s.lane.as_ref().and_then(|l| l.v["window_weight"][&model].as_f64()).unwrap_or(1.0);
            weights[i] = out * w;
        }
        readings.sort_by(|a, b| a.0.cmp(&b.0));
        readings.dedup_by(|a, b| a.0 == b.0);
        let mut used = 0.0;
        for w in readings.windows(2) {
            used += if w[1].2 == w[0].2 { (w[1].1 - w[0].1).max(0.0) } else { w[1].1 };
        }
        let metered: Vec<bool> = self.sides.iter().map(|s| s.phases.iter().any(|p| p["ledger"]["meters"].as_array().is_some_and(|a| !a.is_empty()))).collect();
        let total: f64 = weights.iter().zip(&metered).filter(|(_, &m)| m).map(|(w, _)| w).sum();
        let n = metered.iter().filter(|&&m| m).count().max(1) as f64;
        (0..self.sides.len()).map(|i| {
            if !metered[i] {
                return Value::Null;
            }
            let share = if total > 0.0 { used * weights[i] / total } else { used / n };
            json!({
                "pct": (share * 10.0).round() / 10.0, "match_pct": (used * 10.0).round() / 10.0, "readings": readings.len(),
                "first": readings.first().map(|r| r.1), "last": readings.last().map(|r| r.1),
                "how": "the rise of the plan's used percentage between readings, split by output tokens x the lane's window_weight",
            })
        }).collect()
    }

    fn result(&self, rounds: &[Value], score: [u32; 2], error: Option<&str>) -> Value {
        let labels: Vec<String> = self.sides.iter().map(|s| s.label.clone().unwrap_or("void".into())).collect();
        // a side that failed its build leaves the match unplayed and unrated; one whose records were refused after a round
        // failed too, but every round was played, so the match is rated
        let unplayed = |l: &str| matches!(l, "refused" | "no-script" | "stalled");
        let failed = |l: &str| unplayed(l) || l == "records-refused" || l == DISK_CAP;
        let label = if error.is_some() || labels.iter().any(|l| l == "void") {
            "void"
        } else if labels.iter().any(|l| unplayed(l)) {
            "unrated"
        } else {
            "rated"
        };
        let winner = if rounds.is_empty() || label == "void" {
            Value::Null
        } else if score[0] > score[1] {
            json!("A")
        } else if score[1] > score[0] {
            json!("B")
        } else {
            json!("draw")
        };
        let mut sides = serde_json::Map::new();
        let windows = self.window_shares();
        for (i, s) in self.sides.iter().enumerate() {
            // a retry shares its phase's ledger, so money is counted once a phase (its last row has the total)
            let mut by_phase: BTreeMap<String, (f64, u64, f64, u64)> = BTreeMap::new();
            for p in &s.phases {
                let l = &p["ledger"];
                let n = |k: &str| l[k].as_u64().unwrap_or(0);
                by_phase.insert(p["phase"].as_str().unwrap_or("").into(), (l["usd"].as_f64().unwrap_or(0.0), n("no_usage"), l["estimate_usd"].as_f64().unwrap_or(0.0), n("estimated")));
            }
            let usd: f64 = by_phase.values().map(|v| v.0).sum::<f64>() + 0.0;
            // requests cut short that the proxy estimated: what their estimates add to the counted cost
            let estimate_usd: f64 = by_phase.values().map(|v| v.2).sum::<f64>() + 0.0;
            let estimated: u64 = by_phase.values().map(|v| v.3).sum();
            // a phase's last row has its whole ledger: a session the model edited in the box (the neutral harness puts the host's copy back)
            // and requests the proxy refused for a tool the lane doesn't give: the model's side, so a flag, not a void
            let mut tampered: Vec<(String, Vec<String>)> = vec![];
            let mut blocked: Vec<(String, Vec<String>)> = vec![];
            for p in &s.phases {
                let name = p["phase"].as_str().unwrap_or("").to_string();
                for (key, list) in [("session_tampered", &mut tampered), ("blocked", &mut blocked)] {
                    let what: Vec<String> = p["ledger"][key].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                    match list.iter_mut().find(|t| t.0 == name) {
                        Some(t) => t.1 = what,
                        None => list.push((name.clone(), what)),
                    }
                }
            }
            // requests whose token counts never came (a cut stream): their cost is unknown, so `usd` is a lower bound
            let no_usage: u64 = by_phase.values().map(|v| v.1).sum();
            let mut flags = s.flags.clone();
            let spec = s.spec_json(true);
            if let Some(why) = Harness::of_spec(&spec).and_then(|h| h.mismatch()) {
                flags.push(format!("harness: {why}"));
            }
            for (name, what) in &tampered {
                if !what.is_empty() {
                    flags.push(format!("{name}: session tampered: {}", what.join("; ")));
                }
            }
            for (name, what) in &blocked {
                if !what.is_empty() {
                    let mut kinds: Vec<&str> = what.iter().map(String::as_str).collect();
                    kinds.dedup();
                    flags.push(format!(
                        "{name}: the proxy refused {} request{} for a tool the lane doesn't give ({}): the model's own CLI settings or session asked for it",
                        what.len(),
                        if what.len() == 1 { "" } else { "s" },
                        kinds.join("; ")
                    ));
                }
            }
            if no_usage > 0 {
                flags.push(format!("{no_usage} request{} without token counts: the cost is a lower bound", if no_usage == 1 { "" } else { "s" }));
            }
            if estimated > 0 {
                flags.push(format!(
                    "{estimated} request{} cut short: about ${:.4} more than counted, by the proxy's estimate",
                    if estimated == 1 { "" } else { "s" },
                    (estimate_usd * 1e4).round() / 1e4
                ));
            }
            let secs: f64 = s.phases.iter().map(|p| p["time_s"].as_f64().unwrap_or(0.0)).sum::<f64>() + 0.0;
            sides.insert(SIDE_NAMES[i].into(), json!({
                "spec": spec,
                "label": labels[i],
                "failed": failed(&labels[i]),
                "usd": (usd * 1e4).round() / 1e4,
                "time_s": (secs * 10.0).round() / 10.0,
                "flags": flags,
                "no_usage": no_usage,
                "estimate_usd": (estimate_usd * 1e4).round() / 1e4,
                "window": windows[i],
                "phases": s.phases,
                "scripts": s.scripts,
            }));
        }
        json!({
            "format": "bb1-result/1",
            "id": self.id,
            "label": label,
            "error": error,
            "score": {"A": score[0], "B": score[1]},
            "score_line": format!("A {} : {} B", score[0], score[1]),
            "winner": winner,
            "rounds": rounds,
            "holds": self.holds,
            "sides": sides,
            "prices": self.prices_file.file_name().map(|n| n.to_string_lossy().to_string()),
            "environment": std::fs::read_to_string(self.out.join("match.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map_or(Value::Null, |m| m["environment"].clone()),
            "ended": iso_now(),
        })
    }
}

/// Round k's entry in result.json `rounds`, from the round's neutral summary.json: sides A and B in place of west and
/// east (`order`: the sides that played west and east), and each battle's result. `replay` makes it again to check
/// result.json.
pub fn round_entry(k: u32, order: [usize; 2], summary: &Value) -> Value {
    let side = |w: &str| SIDE_NAMES[if w == "west" { order[0] } else { order[1] }];
    let ab = |v: &Value| json!({SIDE_NAMES[order[0]]: v["west"], SIDE_NAMES[order[1]]: v["east"]});
    let r = &summary["result"];
    let battles: Vec<Value> = summary["battles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let x = &b["result"];
            json!({
                "battle": b["battle"],
                "winner": x["winner"].as_str().map(side),
                "how": x["how"], "ticks": x["ticks"], "armour": ab(&x["armour"]), "margin": x["margin"],
            })
        })
        .collect();
    json!({
        "round": k, "west": SIDE_NAMES[order[0]], "east": SIDE_NAMES[order[1]],
        "winner": r["winner"].as_str().map(side), "points": ab(&r["points"]),
        "ticks": battles.iter().map(|b| b["ticks"].as_u64().unwrap_or(0)).sum::<u64>(),
        "battles": battles,
    })
}

/// The seed of battle b of round k. Battle 1 keeps the seed a round had when a round was one battle.
pub fn battle_seed(seed: u64, k: u32, b: u32) -> u64 {
    if b == 1 {
        crate::rng::derive(seed, &format!("round-{k}"))
    } else {
        crate::rng::derive(seed, &format!("round-{k}-battle-{b}"))
    }
}

/// A round's neutral summary.json (`rounds/k/summary.json`, format bb1-round/1) from its battles' neutral summaries:
/// each battle's result, the points in halves (a win 2, a draw 1 each) and the round's winner, `west`, `east` or null.
/// `score` is the match score before the round, [west, east].
pub fn round_summary(k: u32, rounds: u32, score: [u32; 2], battles: &[Value]) -> Value {
    let winners: Vec<Option<&str>> = battles.iter().map(|s| s["result"]["winner"].as_str()).collect();
    let p = round_points(&winners);
    let winner = if p[0] > p[1] { json!("west") } else if p[1] > p[0] { json!("east") } else { Value::Null };
    let each: Vec<Value> = battles
        .iter()
        .enumerate()
        .map(|(b, s)| json!({"battle": b + 1, "seed": s["seed"], "result": s["result"]}))
        .collect();
    json!({
        "format": "bb1-round/1",
        "round": k, "rounds": rounds, "score": {"west": score[0], "east": score[1]},
        "result": {"winner": winner, "points_halves": {"west": p[0], "east": p[1]}, "points": {"west": halves(p[0]), "east": halves(p[1])}},
        "battles": each,
        "canary": crate::record::CANARY,
    })
}

/// The round's summary.json as one side gets it: `me` and `enemy` for west and east, and no battle seeds.
pub fn round_view(round: &Value, slot: usize) -> Value {
    let (me, en) = (crate::engine::SIDES[slot], crate::engine::SIDES[1 - slot]);
    let who = |w: &Value| match w.as_str() {
        Some(x) if x == me => json!("me"),
        Some(_) => json!("enemy"),
        None => Value::Null,
    };
    let pair = |v: &Value| json!({"me": v[me], "enemy": v[en]});
    let battles: Vec<Value> = round["battles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let r = &b["result"];
            json!({"battle": b["battle"], "result": {"winner": who(&r["winner"]), "how": r["how"], "ticks": r["ticks"], "armour": pair(&r["armour"]), "margin": r["margin"]}})
        })
        .collect();
    let r = &round["result"];
    json!({
        "format": "bb1-round/1", "pov": "me", "side": me, "round": round["round"], "rounds": round["rounds"], "score": pair(&round["score"]),
        "result": {"winner": who(&r["winner"]), "points": pair(&r["points"])},
        "battles": battles,
        "canary": crate::record::CANARY,
    })
}

/// A round's summary.md: neutral (west and east), or for one side (`slot`: you and the enemy).
pub fn round_md(round: &Value, slot: Option<usize>) -> String {
    let n = round["battles"].as_array().map_or(0, Vec::len);
    let k = round["round"].as_u64().unwrap_or(0);
    let mut s = format!("# Round {k}: {n} battle{} on one map\n\n", if n == 1 { "" } else { "s" });
    match slot {
        Some(slot) => {
            s += &format!("Round {k}: {}\n", round_sentence(round, slot).replace(" Battle ", "\nBattle "));
            // design 4.4: the match score after this round and the next round's side (sides swap every round)
            let (me, en) = (crate::engine::SIDES[slot], crate::engine::SIDES[1 - slot]);
            let won = |x: &str| round["score"][x].as_u64().unwrap_or(0) + u64::from(round["result"]["winner"].as_str() == Some(x));
            let rounds = round["rounds"].as_u64().unwrap_or(0);
            s += &format!("Match: you {}, the enemy {}.", won(me), won(en));
            s += &if k < rounds { format!(" Round {}: you start {en}.\n", k + 1) } else { " That was the last round.\n".to_string() };
        }
        None => {
            let r = &round["result"];
            let pts = format!("west {}, east {}", r["points"]["west"].as_str().unwrap_or("0"), r["points"]["east"].as_str().unwrap_or("0"));
            s += &match r["winner"].as_str() {
                Some(w) => format!("{w} won the round on points ({pts}).\n"),
                None => format!("A draw on points ({pts}).\n"),
            };
            for b in round["battles"].as_array().into_iter().flatten() {
                let x = &b["result"];
                s += &format!("Battle {}: {} ({}, {} ticks).\n", b["battle"], x["winner"].as_str().map(|w| format!("{w} won")).unwrap_or("a draw".into()), x["how"].as_str().unwrap_or(""), x["ticks"]);
            }
        }
    }
    s += &format!("\nEach battle's full record is in its folder: {}.\n", (1..=n).map(|b| format!("{b}/")).collect::<Vec<_>>().join(", "));
    s
}

/// The CPU and memory limits of the cgroup a process is in (cgroup v2), as the kernel has them.
pub fn cgroup_limits(pid: u32) -> Value {
    let cg = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    let Some(path) = cg.lines().find_map(|l| l.strip_prefix("0::")) else { return Value::Null };
    let d = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
    let r = |f: &str| std::fs::read_to_string(d.join(f)).ok().map(|s| s.trim().to_string());
    json!({"cgroup": path.rsplit('/').next(), "cpu.max": r("cpu.max"), "memory.max": r("memory.max"), "memory.swap.max": r("memory.swap.max")})
}

/// How long the runner waits for an arena's socket by default (config `arena.start_s`). The arena loads its VM and starts
/// in a scope first; on a loaded machine (load 11 on 12 threads) that took longer than the 20 s this used to be.
const ARENA_START_S: f64 = 120.0;

/// Waits until the arena accepts a connection on `sock`, for at most `limit`. A process that has exited is reported at
/// once, with its status and the end of its log; one that is still running when the time is up is reported with the time
/// and the machine's load, so a slow machine and a broken arena read differently.
pub fn wait_for_socket(sock: &Path, child: &mut Child, log: &Path, limit: Duration) -> Result<(), String> {
    let t0 = Instant::now();
    let tail = || {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().rev().take(5).collect();
        if lines.is_empty() { "its log is empty".to_string() } else { format!("the end of its log: {}", lines.into_iter().rev().collect::<Vec<_>>().join(" | ")) }
    };
    // up = the arena accepts a connection: a path that is there (an old socket, a file) is not enough
    while !accepts(sock) {
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!("it exited with {st} before it made its socket; {}", tail()));
        }
        if t0.elapsed() > limit {
            let load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|l| l.split_whitespace().next().map(String::from)).unwrap_or("?".into());
            return Err(format!("no socket after {:.0} s, and it is still running (machine load {load}); {}", limit.as_secs_f64(), tail()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Whether a listener accepts connections on `sock`. A socket's path may be at most 107 bytes, and a match folder's can be
/// longer (`.../matches/<id>/sides/A/arena/arena.sock`; the arena itself binds it as /run/arena/arena.sock in its box),
/// so the connect goes through the folder's open descriptor: `/proc/self/fd/<n>/arena.sock`.
/// Whether the user's systemd manager makes scopes here (the arena's and the box's caps need it).
fn systemd_scopes() -> bool {
    Command::new("systemd-run").args(["--user", "--scope", "--quiet", "--collect", "--", "true"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn accepts(sock: &Path) -> bool {
    use std::os::unix::io::AsRawFd;
    let (Some(dir), Some(name)) = (sock.parent(), sock.file_name()) else { return false };
    let Ok(d) = std::fs::File::open(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }) else { return false };
    std::os::unix::net::UnixStream::connect(Path::new(&format!("/proc/self/fd/{}", d.as_raw_fd())).join(name)).is_ok()
}

/// How long a hold from a lane waits for the plan's window when neither the provider nor a hook says when it has room.
const LANE_HOLD_RETRY_S: f64 = 300.0;

/// What hand_in adds to a turn's `limits_hit` when tank.js is not a plain file (see src/hostfile.rs); finish() reads it.
const HOST_FILE_REFUSED: &str = "host file refused: ";
/// A turn's `ended` when its lane's write into the side's home/ was refused (a `host-refused` ledger line).
const HOME_REFUSED: &str = "home-refused";
/// A turn's `ended`, and a side's label after a break, when the side went over its disk cap (`over_disk`).
const DISK_CAP: &str = "disk-cap";
/// The most entries the disk walk counts in a side's home/ and work/ together.
const DISK_WALK_MAX: u32 = 100_000;
/// The files `free_disk` removes: this size or more (16 MiB; a side's whole work/ was at most 13 MB in real matches).
const FREE_MIN_BYTES: u64 = 16 << 20;

/// The signal that asked the runner to stop the match (SIGINT, SIGTERM or SIGHUP), 0 while none came. A lane runs in a
/// process group of its own, so the runner's signal never reaches it: without this a stopped runner left its lanes
/// running, able to spend the plan. The handler only sets the number; the runner
/// sees it within one poll and stops the match (`reap_turns`).
static STOP: AtomicI32 = AtomicI32::new(0);
const STOP_SIGNALS: [(i32, &str); 3] = [(2, "SIGINT"), (15, "SIGTERM"), (1, "SIGHUP")];

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
}

extern "C" fn on_stop_signal(sig: i32) {
    // the first signal names the stop: a second one (a SIGTERM after a SIGHUP) doesn't change the record, nor skip the
    // cleanup, which is already under way
    let _ = STOP.compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst);
}

/// Sends SIGINT, SIGTERM and SIGHUP to `on_stop_signal` (a child's exec puts them back to the default).
fn catch_stop_signals() {
    for (n, _) in STOP_SIGNALS {
        // SAFETY: the handler only stores into an atomic, which is async-signal-safe
        unsafe {
            signal(n, on_stop_signal as extern "C" fn(i32) as usize);
        }
    }
}

/// The name of the signal that asked for a stop, once one came.
fn stop_asked() -> Option<&'static str> {
    let n = STOP.load(Ordering::SeqCst);
    STOP_SIGNALS.iter().find(|s| s.0 == n).map(|s| s.1)
}

/// The exit code of a stopped match (`battlebench match`): 128 + the signal's number, as a shell gives a job a signal
/// ended (130 SIGINT, 143 SIGTERM, 129 SIGHUP), but after every lane was cut and has exited. Not 0 (a match that ran to
/// its end, a void one too), nor 1 (a refused or failed run). None when `err` is not a stop.
pub fn stopped_exit_code(err: &str) -> Option<u8> {
    let n = STOP.load(Ordering::SeqCst);
    (n != 0 && err.starts_with("stopped: ")).then_some(128 + n as u8)
}

/// The runner's error for a stopped match (result.json `error`, and `stopped` beside it).
fn stop_error(sig: &str) -> String {
    format!("stopped: {sig} to the runner; every lane was cut and has exited")
}

/// A length of time in words: seconds, minutes or hours.
fn span(s: f64) -> String {
    if s >= 3600.0 {
        format!("{:.1} h", s / 3600.0)
    } else if s >= 60.0 {
        format!("{:.0} min", s / 60.0)
    } else {
        format!("{s:.0} s")
    }
}

fn describe(s: &SideSpec) -> String {
    match s {
        SideSpec::Lane { lane, model, effort } => format!("{model}{} ({lane} lane)", effort.as_ref().map(|e| format!(" at {e}")).unwrap_or_default()),
        SideSpec::House(b) => format!("house bot {b}"),
    }
}

/// The first line that says what failed, from `arena check`'s output.
pub fn first_error(out: &str) -> String {
    let lines: Vec<&str> = out.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.starts_with("setup: ") && !l.starts_with("setup: ok") {
            return l.trim_start_matches("setup: ").trim().to_string();
        }
        if l.starts_with("errors: ") && l != &"errors: 0" {
            if let Some(n) = lines.get(i + 1) {
                return n.trim().to_string();
            }
        }
    }
    lines.iter().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().trim_end_matches('.').to_string()).unwrap_or("the check failed".into())
}

pub fn summary_md(v: &Value) -> String {
    let mut s = format!("# Match {}\n\n{} — {}\n\n", v["id"].as_str().unwrap_or(""), v["label"].as_str().unwrap_or(""), v["score_line"].as_str().unwrap_or(""));
    for n in SIDE_NAMES {
        let sd = &v["sides"][n];
        let spec = &sd["spec"];
        // "claude-opus-5-5 · medium · Claude Code 2.1.300 (api-key/claude)": the harness is a variable (design 7.2)
        let who = match Harness::of_spec(spec) {
            None => format!("house bot {}", spec["bot"].as_str().unwrap_or("")),
            Some(h) => format!("{}{} · {} ({})", spec["model"].as_str().unwrap_or(""), spec["effort"].as_str().map(|e| format!(" · {e}")).unwrap_or_default(), h.label(), spec["lane"].as_str().unwrap_or("")),
        };
        s += &format!("- Side {n}: {who}: {}, ${:.4}, {:.0} s", sd["label"].as_str().unwrap_or(""), sd["usd"].as_f64().unwrap_or(0.0), sd["time_s"].as_f64().unwrap_or(0.0));
        let flags: Vec<String> = sd["flags"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if !flags.is_empty() {
            s += &format!(" (flags: {})", flags.join("; "));
        }
        s.push('\n');
    }
    if let Some(sig) = v["stopped"]["signal"].as_str() {
        s += &format!("- Stopped at {}: {sig} to the runner. Every lane was cut and has exited; the match is void\n", v["stopped"]["at"].as_str().unwrap_or(""));
    }
    let holds = v["holds"].as_array().cloned().unwrap_or_default();
    if !holds.is_empty() {
        let each: Vec<String> = holds.iter().map(|h| format!("{} for {} ({})", h["phase"].as_str().unwrap_or(""), span(h["s"].as_f64().unwrap_or(0.0)), h["why"].as_str().unwrap_or(""))).collect();
        s += &format!("- Held by our caps, both clocks stopped, no side cut: {}\n", each.join("; "));
    }
    s.push('\n');
    for r in v["rounds"].as_array().into_iter().flatten() {
        let won = r["winner"].as_str().map(|w| format!("side {w} won")).unwrap_or("a draw".into());
        match r["battles"].as_array() {
            // a match of one battle a round, before the rounds had battles
            None => s += &format!("- Round {}: west {}; {won} ({}, {} ticks)\n", r["round"], r["west"].as_str().unwrap_or(""), r["how"].as_str().unwrap_or(""), r["ticks"]),
            Some(bs) => {
                let each: Vec<String> = bs.iter().map(|b| format!("{} ({}, {} ticks)", b["winner"].as_str().map(|w| format!("{w} won")).unwrap_or("a draw".into()), b["how"].as_str().unwrap_or(""), b["ticks"])).collect();
                s += &format!(
                    "- Round {}: west {}; {won}, points A {} B {}: {}\n",
                    r["round"],
                    r["west"].as_str().unwrap_or(""),
                    r["points"]["A"].as_str().unwrap_or(""),
                    r["points"]["B"].as_str().unwrap_or(""),
                    each.join("; ")
                );
            }
        }
    }
    s
}

/// `battlebench match …`
pub fn main(args: &[String]) -> Result<(), String> {
    let arg = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1).cloned());
    let a = SideSpec::parse(&arg("--a").ok_or("--a LANE:MODEL[:EFFORT] or house:BOT")?)?;
    let b = SideSpec::parse(&arg("--b").ok_or("--b LANE:MODEL[:EFFORT] or house:BOT")?)?;
    let root = boxes::root();
    let deal = arg("--deal").map(|d| if d.contains('/') || d.ends_with(".json") { PathBuf::from(d) } else { root.join("deals").join(format!("{d}.json")) }).unwrap_or(root.join("deals/bb1.json"));
    let num = |s: &str| -> Result<u64, String> {
        match s.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16),
            None => s.parse(),
        }
        .map_err(|_| format!("not a seed: {s:?}"))
    };
    let maps = match (arg("--maps"), arg("--set")) {
        (Some(m), _) => Some(m.split(',').map(num).collect::<Result<Vec<_>, _>>()?),
        (None, Some(f)) => {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?).map_err(|e| format!("{f}: {e}"))?;
            Some(v["maps"].as_array().ok_or(format!("{f}: no maps"))?.iter().map(|x| x.as_u64().ok_or("a map seed is a number".to_string())).collect::<Result<Vec<_>, _>>()?)
        }
        _ => None,
    };
    let opts = Opts {
        sides: [a, b],
        deal,
        out: arg("--out").map(PathBuf::from),
        id: arg("--id"),
        maps,
        seed: arg("--seed").map(|s| num(&s)).transpose()?,
        wait: args.iter().any(|a| a == "--wait"),
    };
    let mut r = Runner::new(&opts)?;
    let out = r.out.clone();
    let v = r.run(&opts)?;
    println!("{}", summary_md(&v));
    println!("Match folder: {}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runner's ledger lines stay whole while another writer appends its own lines to the same file, as a lane's
    /// proxy does (one write a line, Node's appendFileSync).
    #[test]
    fn a_ledger_line_is_never_torn_by_the_lanes_line() {
        let p = std::env::temp_dir().join(format!("bb-runner-ledger-{}", std::process::id()));
        std::fs::write(&p, "").unwrap();
        let lane = {
            let p = p.clone();
            std::thread::spawn(move || {
                for i in 0..3000 {
                    let line = format!("{}\n", json!({"t": iso_now(), "type": "meter", "at": "end", "n": i}));
                    std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(line.as_bytes()).unwrap();
                }
            })
        };
        for i in 0..3000 {
            append_line(&p, &json!({"type": "pause-start", "t": iso_now(), "why": format!("hold: the plan's usage window ({i})")})).unwrap();
        }
        lane.join().unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        let torn: Vec<&str> = text.lines().filter(|l| serde_json::from_str::<Value>(l).is_err()).collect();
        assert!(torn.is_empty(), "{} torn lines, the first: {:?}", torn.len(), torn.first());
        assert_eq!(text.lines().filter(|l| l.contains("pause-start")).count(), 3000);
    }
}
