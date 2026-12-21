//! `battlebench sheet`: the stat sheet of a finished match, a fight card with the two models side by side.
//!
//! The sheet is made from the match folder's own records and nothing else: `result.json`, `match.json`, each round's
//! `ticks.csv`, `shells.csv`, `events.jsonl`, `orders.csv`, `summary.json`, `map.json` and `scripts/`, and each side's
//! break notes. It calls no model, reads no clock and draws no random number, so the same folder gives the same bytes.
//! Every number is counted with whole numbers (positions in thousandths of a tile); the only floating point is a
//! square root, which is exact to the last bit on every machine. A number the records can't support is not made up:
//! `LEFT_OUT` says which ones and why, and the sheet prints that list.
//!
//! One definition per number: `GLOSSARY` is the only place a number is explained, and the page prints it.

use serde_json::{json, Map as JMap, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::hostfile::{host_dir, open_host_file, read_host_text};
use crate::rules::fixed;
use crate::viewer::{html_escape, lines_changed, side_names};

const TEMPLATE: &str = include_str!("../viewer/sheet.html");
const CSS: &str = include_str!("../viewer/sheet.css");
pub const FORMAT: &str = "bb1-sheet/1";

/// The most the sheet reads of one record file.
const READ_MAX: u64 = 256 << 20;
/// Range bands in thousandths of a tile: close is under 8 tiles, mid under 16, far is the rest.
const CLOSE: i64 = 8_000;
const MID: i64 = 16_000;
/// Longest line of a break note kept, in characters.
const NOTE_LINE_MAX: usize = 600;

/// (key, name, definition). The page's rows take their name from here, and the glossary prints every entry.
pub const GLOSSARY: &[(&str, &str, &str)] = &[
    ("time", "Time",
     "A tick is one step of the engine; 20 ticks are 1 s. Times inside a round are game time (m:ss.t). Time used by a side is working time: the sum of its phases' time_s in result.json (holds and pauses are not in it)."),
    ("tokens", "Tokens",
     "The sum, over all of a side's phases, of the token counts in each phase's ledger (a retry shares its phase's ledger, so a phase is counted once): output, input, cache read and cache write. Thinking tokens are part of output; their count is listed beside it when the ledger has one."),
    ("cost", "Cost on paper",
     "The side's dollars at list price, from the price file the match names (result.json: usd). It is not what was paid."),
    ("window", "Plan window",
     "The share of the plan's usage window this side used during the match, as result.json recorded it: the rise of the plan's used percentage between meter readings, split between the two sides by output tokens times the lane's window weight. Not shown for a side without a plan meter."),
    ("window_match", "Plan window, the match",
     "The whole rise of the plan's used percentage during the match (result.json: window.match_pct), before it is split between the sides. Over 100% means the window reset during the match."),
    ("harness", "Harness",
     "The program that ran the model's turns: Claude Code, Codex, the Battle Bench harness (bbn) or a stand-in. It is a variable of the result, like the model and its effort, so two sides with one model and one effort in two harnesses are two players. The name and version come from the lane's lane.json; when the lane wrote the version it really ran (lane-info.json), that version is shown, and a difference is flagged. A match made before lane.json named its harness shows the harness its lane meant (api-key/claude and plan/minimax are Claude Code, codex lanes are Codex, test lanes are the stand-in), marked as worked out."),
    ("flags", "Flags",
     "What result.json flagged on this side (its flags): a limit it hit, a script kept because the hand-in failed the check, a note over its cap, a session edited in the box, requests without token counts. One flag a line, as the runner wrote it; \"none\" when there is no flag. A flag is a fact about how the side's run went, not a penalty."),
    ("context", "Context",
     "The size of the conversation sent with a request: input tokens, cached or not, as the proxy counted them in the ledger. Shown for the first and the last request of the build and of each break, with the number of requests. Compactions: Claude Code's or Codex's own summaries of the conversation, counted from Claude Code's output and from the requests Codex makes for them. Trims: the neutral harness's rule that cuts old tool results to a stub (the ledger's trim lines). A side that was neither compacted nor trimmed saw its whole conversation every time."),
    ("shots", "Shots",
     "Shells the tank fired (rows of shells.csv with that owner)."),
    ("hits", "Hits",
     "Shells of the tank that burst on the other tank."),
    ("accuracy", "Accuracy",
     "Hits divided by shots, in percent. Not shown without shots."),
    ("bands", "Accuracy by range",
     "Shots and hits sorted by the range of the shot: the distance between the two tank centres in the tick before the shell appeared (the state the script saw when it chose to fire). Close is under 8 tiles, mid is 8 to under 16 tiles, far is 16 tiles or more."),
    ("wall", "Shots into walls",
     "Shells of the tank that burst on a wall. Shells still in the air when the round ended are counted apart; shots = hits + walls + still in the air."),
    ("blind", "Shots out of sight",
     "Shots fired when the two tanks were out of sight of each other in the tick before the shell appeared."),
    ("first_hit", "First hit",
     "The tick (see Time) and game time of the tank's first hit on the enemy, and which shot of the round it was. Over the match: the mean of those ticks over the rounds that had a hit."),
    ("dealt", "Damage dealt",
     "The sum of the damage of the tank's hits on the enemy, in armour points (a hit takes 10 armour, pack/RULES.md)."),
    ("taken", "Damage taken",
     "The sum of the damage of the enemy's hits on the tank, and apart from it the zone damage. Each hit counts its full 10 and each zone tick its 1, also when the tank had less armour left (the last hit on a tank with 3 left, the zone in the tick a hit destroyed it), so armour at the start minus armour left can be a few points less than shell damage taken plus zone damage."),
    ("armour", "Armour left",
     "Armour in the last tick's row of ticks.csv. Over the match: the sum over the rounds, with the start armour of each round beside it."),
    ("enemy_accuracy", "Enemy accuracy against it",
     "The enemy's hits on the tank divided by the enemy's shots, in percent."),
    ("sight", "In sight",
     "Ticks whose row of ticks.csv says the tanks could see each other. Sight works both ways (pack/RULES.md), so this is one number for both tanks, shown once."),
    ("zone", "Zone damage",
     "The damage the tank took outside the closing zone (events of type zone)."),
    ("distance", "Distance moved",
     "The sum of the straight steps between the tank's positions in consecutive ticks, from the first tick to the tick it was destroyed (or the last tick), in tiles."),
    ("speed", "Average speed",
     "Distance moved divided by the seconds the tank was alive (steps divided by 20), in tiles per second."),
    ("still", "Standing still",
     "Ticks the tank was alive with a speed of 0.000 in ticks.csv, and their share of its alive ticks."),
    ("range", "Range",
     "The distance between the two tank centres, tick by tick, from the first tick to the first tick a tank was destroyed (or the last tick). Average, median and the time under 8 tiles are one set of numbers for both tanks, shown once. Over the match: the average and the median over every such tick of every round."),
    ("range_shots", "Range at its shots",
     "The mean of the range (as defined for accuracy by range) over the tank's shots."),
    ("sight_to_shot", "Sighting to first shot",
     "Ticks from the round's first sight-gained event to the tank's first shot that appeared after it. Not shown when the tanks never saw each other or the tank fired no shot after. Over the match: the mean over the rounds that have one."),
    ("reload", "Reload use",
     "Shots divided by shots possible. Possible is the alive ticks divided by the reload in the round's rules (40 ticks), rounded up: a gun that fires on the first tick and again every time it is ready."),
    ("script_size", "Script size",
     "Bytes and lines of the round's script (rounds/k/scripts/west.js or east.js). Not shown for a house bot."),
    ("script_change", "Change at the break",
     "At the break before a round: the script of that round against the script of the round before, by bytes (kept: the same bytes) and, when it changed, the lines added and removed. 'Kept, the hand-in failed' is a flag in result.json: the check refused the new script and the old one played."),
    ("ops", "Ops",
     "What the script's ticks cost, from orders.csv, in ops (the operations the script's VM counts; a tick may use 100 M, pack/API.md): the median and the largest of one tick. Shown as 26.0 k for thousands and 41.9 M for millions, with one decimal. Over the match: the median of every tick of every round, and the largest."),
    ("errors", "Script errors",
     "Errors: ticks where the script threw an error (summary.json). Ignored orders: events of type warning. Ticks without orders: ticks in orders.csv whose outcome is not ok (an error, a soft stop, a restart or a dead VM)."),
    ("note", "Break note",
     "The side's notes/round-k.md, k the round just played: the task asks for a decision summary of at most 80 words (what it changed or kept, and why). The Breaks card shows the whole note up to 1,200 characters with its word count, and marks a note over 80 words. The JSON's breaks_before note holds its first two lines that have anything in them (a line cut at 600 characters)."),
    ("story", "Break story",
     "What the side did in the build and in each break, in one short line, from its own tool calls (phases/<phase>/lane.out) by fixed rules, with no model (src/breaks.rs). The line names the top five kinds of activity, ranked by the time of the calls they are part of (a call with parts of several kinds counts for each kind; a lane with no timestamps is ranked by calls), with their counts. Saving copies, writing its notes and checking its budget are not in the line. The rest are in What it did, with the lists of files and opponents. A kind's own time (see What it did) is shown beside it when it is 30 s or more. The first time is the phase's working time (time_s). Battles count from the side's arena log when its lines carry their time and kind (they are tied to the phase that had started last), else from the commands: battle and ghost 1, series 2 per map (20 maps unless --maps says), with simple for loops over listed words expanded. A part of a command that no rule fits is listed under Other with the command."),
    ("activity", "What it did",
     "The kinds of activity in a phase, with the tool calls of each kind and their time. A call's time runs from the end of the request that asked for it (the ledger's t) to its result's timestamp. A call with parts of several kinds (write a file, run it, play battles) is counted once for each kind, but its time is never split: it all goes to the call's first kind in this list's order, and the other kinds' rows say how many of their calls are timed under which kind. So a kind can show many calls and almost no time. Self-play is a battle against a .js file of the side's own (an older version, or its own copy of how it thinks the enemy plays). Ghost battles drive the enemy's recorded path of a round (arena ghost). Its own code: files it wrote (.js, .py, .sh, .ts) and the code it ran with node or python, a file or inline. Tests: arena check, tsc, node --check, or tank.js run with node. Times are not shown for a lane whose log has no timestamps."),
    ("thinking", "Thinking between calls",
     "The model's own time in a phase: from each tool result (or the phase's start) to the end of the next request, plus the last answer. It includes writing, not only thinking. A pause or a hold is not in it, and a retry's requests count only for the retry. A phase with no tool calls thinks from its start to its last request."),
    ("score", "Score",
     "Rounds won by each side, from result.json. A round of several battles goes to the side with more battle points (a battle won 1, a draw ½). A drawn round counts for neither."),
    ("battles", "Battles",
     "A round is three battles (the deal's number) on the same map with the same two scripts; only the seeds of the tanks' Math.random differ. A round's numbers are added over its battles, and the match's over every battle. Where a definition says the round, read the battle: a first hit, a sighting and the last tick's armour are each battle's. The means over the match (first hit, sighting to first shot) are over the battles that have one. A match made when a round was one battle has one battle a round."),
];

/// Numbers asked for that the records can't give. The sheet prints this list and the JSON carries it.
pub const LEFT_OUT: &[(&str, &str)] = &[
    ("Time seen against time seeing",
     "Sight works both ways: if one tank sees the other, the other sees it. The records hold one value for both, so the two times are equal. It is shown once, as In sight."),
];

fn gloss(key: &str) -> &'static str {
    GLOSSARY.iter().find(|g| g.0 == key).map(|g| g.1).unwrap_or_else(|| panic!("no glossary entry {key}"))
}

// ---- reading -------------------------------------------------------------------------------------------------

fn text_in(dir: &Path, rel: &str) -> Result<String, String> {
    read_host_text(dir, rel, READ_MAX)
}

fn json_in(dir: &Path, rel: &str) -> Result<Value, String> {
    serde_json::from_str(&text_in(dir, rel)?).map_err(|e| format!("{}: {e}", dir.join(rel).display()))
}

/// A CSV file with a header, as rows of (column name → text). The record's CSV never quotes a field.
fn csv_in(dir: &Path, rel: &str) -> Result<Vec<Vec<String>>, String> {
    let t = text_in(dir, rel)?;
    let mut lines = t.lines();
    lines.next().ok_or_else(|| format!("{rel}: empty"))?;
    Ok(lines.filter(|l| !l.is_empty()).map(|l| l.split(',').map(String::from).collect()).collect())
}

fn dec(s: &str, places: u32, what: &str) -> Result<i64, String> {
    fixed(s, places).map_err(|e| format!("{what}: {e}"))
}

fn int(s: &str, what: &str) -> Result<i64, String> {
    s.trim().parse().map_err(|_| format!("{what}: not a whole number: {s:?}"))
}

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn read_bytes(dir: &Path, rel: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut b = vec![];
    open_host_file(dir, rel)?.take(READ_MAX).read_to_end(&mut b).map_err(|e| format!("{rel}: {e}"))?;
    Ok(b)
}

/// The first two lines of a text file that have anything in them, as written (a line cut at `NOTE_LINE_MAX` characters gets an ellipsis).
fn first_two_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .take(2)
        .map(|l| {
            let l = l.trim_end_matches('\r');
            if l.chars().count() > NOTE_LINE_MAX {
                format!("{}…", l.chars().take(NOTE_LINE_MAX).collect::<String>())
            } else {
                l.to_string()
            }
        })
        .collect()
}

// ---- counting ------------------------------------------------------------------------------------------------

/// The sqrt of a whole number, as thousandths of a tile (an f64 square root is correctly rounded, so it is exact
/// to the last bit everywhere).
fn root(d2: i64) -> f64 {
    (d2 as f64).sqrt()
}

/// `round(a / b * 1000) / 10`: a percentage to one decimal, with whole-number arithmetic. None when b is 0.
fn pct(a: i64, b: i64) -> Option<f64> {
    (b > 0).then(|| ((a * 2000 + b) / (2 * b)) as f64 / 10.0)
}

/// A float to `places` decimals (the number is printed as the shortest text that reads back the same).
fn rnd(x: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (x * k).round() / k
}

fn opt(v: Option<f64>) -> Value {
    v.map_or(Value::Null, |x| json!(x))
}

#[derive(Clone, Default)]
struct Band {
    shots: i64,
    hits: i64,
}

/// What one tank did in one round, or in several (added together). Counts and sums, so the match is the sum of its rounds.
#[derive(Clone, Default)]
struct Acc {
    rounds: i64,
    // shooting
    shots: i64,
    hits: i64,
    wall: i64,
    flying: i64,
    blind: i64,
    bands: [Band; 3],
    range_at_shots: f64, // thousandths of a tile, summed over shots
    first_hits: Vec<(i64, i64)>, // per round with a hit: tick, shot number
    // damage
    dealt: i64,
    taken: i64,
    zone: i64,
    armour_left: i64,
    armour_start: i64,
    // defence: the other tank's shooting
    enemy_shots: i64,
    enemy_hits: i64,
    // movement
    alive_ticks: i64,
    steps: i64,
    distance: f64, // thousandths of a tile
    still: i64,
    // tempo
    sight_to_shot: Vec<i64>,
    possible: i64,
    // script
    script: Option<ScriptAcc>,
}

#[derive(Clone, Default)]
struct ScriptAcc {
    bytes: Vec<i64>,
    lines: Vec<i64>,
    ops: Vec<i64>,
    ops_max: i64,
    errors: i64,
    warnings: i64,
    not_ok: i64,
}

impl Acc {
    fn add(&mut self, o: &Acc) {
        self.rounds += o.rounds;
        self.shots += o.shots;
        self.hits += o.hits;
        self.wall += o.wall;
        self.flying += o.flying;
        self.blind += o.blind;
        for i in 0..3 {
            self.bands[i].shots += o.bands[i].shots;
            self.bands[i].hits += o.bands[i].hits;
        }
        self.range_at_shots += o.range_at_shots;
        self.first_hits.extend(&o.first_hits);
        self.dealt += o.dealt;
        self.taken += o.taken;
        self.zone += o.zone;
        self.armour_left += o.armour_left;
        self.armour_start += o.armour_start;
        self.enemy_shots += o.enemy_shots;
        self.enemy_hits += o.enemy_hits;
        self.alive_ticks += o.alive_ticks;
        self.steps += o.steps;
        self.distance += o.distance;
        self.still += o.still;
        self.sight_to_shot.extend(&o.sight_to_shot);
        self.possible += o.possible;
        if let Some(s) = &o.script {
            let m = self.script.get_or_insert_with(ScriptAcc::default);
            m.bytes.extend(&s.bytes);
            m.lines.extend(&s.lines);
            m.ops.extend(&s.ops);
            m.ops_max = m.ops_max.max(s.ops_max);
            m.errors += s.errors;
            m.warnings += s.warnings;
            m.not_ok += s.not_ok;
        }
    }

    fn json(&self, one_round: bool) -> Value {
        let band = |i: usize| json!({"shots": self.bands[i].shots, "hits": self.bands[i].hits, "accuracy_pct": opt(pct(self.bands[i].hits, self.bands[i].shots))});
        let mean = |v: &[(i64, i64)]| -> Value {
            if v.is_empty() {
                Value::Null
            } else {
                json!(rnd(v.iter().map(|x| x.0).sum::<i64>() as f64 / v.len() as f64, 1))
            }
        };
        let first_hit = if one_round {
            match self.first_hits.first() {
                Some(&(tick, shot)) => json!({"tick": tick, "clock": crate::fmt::clock(tick as u32), "shot": shot}),
                None => Value::Null,
            }
        } else {
            json!({"rounds_with_a_hit": self.first_hits.len(), "mean_tick": mean(&self.first_hits), "ticks": self.first_hits.iter().map(|x| x.0).collect::<Vec<_>>()})
        };
        let stl = if one_round {
            self.sight_to_shot.first().map_or(Value::Null, |v| json!(v))
        } else if self.sight_to_shot.is_empty() {
            json!({"rounds": 0, "mean": null, "ticks": []})
        } else {
            let n = self.sight_to_shot.len() as f64;
            json!({"rounds": self.sight_to_shot.len(), "mean": rnd(self.sight_to_shot.iter().sum::<i64>() as f64 / n, 1), "ticks": self.sight_to_shot})
        };
        let secs = self.steps as f64 / 20.0;
        let script = match &self.script {
            None => Value::Null,
            Some(s) => {
                let mut ops = s.ops.clone();
                ops.sort_unstable();
                json!({
                    "bytes": if one_round { json!(s.bytes[0]) } else { json!(s.bytes) },
                    "lines": if one_round { json!(s.lines[0]) } else { json!(s.lines) },
                    "ops_median": median_i(&ops), "ops_max": s.ops_max,
                    "errors": s.errors, "ignored_orders": s.warnings, "ticks_without_orders": s.not_ok,
                })
            }
        };
        json!({
            "rounds": self.rounds,
            "shooting": {
                "shots": self.shots, "hits": self.hits, "accuracy_pct": opt(pct(self.hits, self.shots)),
                "by_range": {"close": band(0), "mid": band(1), "far": band(2)},
                "walls": self.wall, "flying": self.flying, "out_of_sight": self.blind,
                "range_at_shots_tiles": opt((self.shots > 0).then(|| rnd(self.range_at_shots / self.shots as f64 / 1000.0, 2))),
                "first_hit": first_hit,
            },
            "damage": {
                "dealt": self.dealt, "taken": self.taken, "zone": self.zone,
                "armour_left": self.armour_left, "armour_start": self.armour_start,
            },
            "defence": {
                "enemy_shots": self.enemy_shots, "enemy_hits": self.enemy_hits,
                "enemy_accuracy_pct": opt(pct(self.enemy_hits, self.enemy_shots)), "zone_damage": self.zone,
            },
            "movement": {
                "alive_ticks": self.alive_ticks, "distance_tiles": rnd(self.distance / 1000.0, 2),
                "avg_speed_tiles_per_s": opt((self.steps > 0).then(|| rnd(self.distance / 1000.0 / secs, 2))),
                "still_ticks": self.still, "still_pct": opt(pct(self.still, self.alive_ticks)),
            },
            "tempo": {
                "sight_to_first_shot_ticks": stl,
                "shots_possible": self.possible,
                "reload_use_pct": opt(pct(self.shots, self.possible)),
            },
            "script": script,
        })
    }
}

fn median_i(sorted: &[i64]) -> Value {
    match sorted.len() {
        0 => Value::Null,
        n if n % 2 == 1 => json!(sorted[n / 2]),
        n => json!(rnd((sorted[n / 2 - 1] + sorted[n / 2]) as f64 / 2.0, 1)),
    }
}

/// The two tanks together: what is one number for both.
#[derive(Clone, Default)]
struct Shared {
    ticks: i64,
    in_sight: i64,
    /// squared distances in thousandths of a tile squared, one per tick up to the first destruction
    range2: Vec<i64>,
}

impl Shared {
    fn add(&mut self, o: &Shared) {
        self.ticks += o.ticks;
        self.in_sight += o.in_sight;
        self.range2.extend(&o.range2);
    }

    fn json(&self) -> Value {
        let n = self.range2.len() as i64;
        let mut r: Vec<f64> = self.range2.iter().map(|&d| root(d)).collect();
        let mean = (n > 0).then(|| rnd(r.iter().sum::<f64>() / n as f64 / 1000.0, 2));
        r.sort_by(f64::total_cmp);
        let median = match r.len() {
            0 => None,
            l if l % 2 == 1 => Some(rnd(r[l / 2] / 1000.0, 2)),
            l => Some(rnd((r[l / 2 - 1] + r[l / 2]) / 2.0 / 1000.0, 2)),
        };
        let close = self.range2.iter().filter(|&&d| d < CLOSE * CLOSE).count() as i64;
        json!({
            "ticks": self.ticks, "in_sight_ticks": self.in_sight, "in_sight_pct": opt(pct(self.in_sight, self.ticks)),
            "range": {
                "ticks": n, "avg_tiles": opt(mean), "median_tiles": opt(median),
                "close_ticks": close, "close_pct": opt(pct(close, n)),
            },
        })
    }
}

fn band_of(d2: i64) -> usize {
    if d2 < CLOSE * CLOSE {
        0
    } else if d2 < MID * MID {
        1
    } else {
        2
    }
}

/// One round: the two tanks' counts (west, east) and what they share.
struct RoundCount {
    tanks: [Acc; 2],
    shared: Shared,
    ticks: i64,
}

const TANKS: [&str; 2] = ["west", "east"];

/// One battle's record folder (`rec`, relative to the match folder), named `what` in an error.
fn count_battle(dir: &Path, rec: &str, what: &str, scripts: [bool; 2]) -> Result<RoundCount, String> {
    let rel = |f: &str| format!("{rec}/{f}");
    let at = |f: &str| format!("{what}: {f}");
    let rows = csv_in(dir, &rel("ticks.csv"))?;
    // ticks.csv: tick,tank,x,y,hull,speed,turret,armour,reload,sees; two rows a tick, west first
    struct P {
        x: i64,
        y: i64,
        speed: i64,
        armour: i64,
        sees: bool,
    }
    let mut pos: Vec<[P; 2]> = vec![];
    for (i, r) in rows.iter().enumerate() {
        if r.len() < 10 {
            return Err(at("ticks.csv: a short row"));
        }
        let t = TANKS.iter().position(|n| *n == r[1]).ok_or_else(|| at("ticks.csv: a tank that is not west or east"))?;
        if int(&r[0], "tick")? != (i / 2) as i64 || t != i % 2 {
            return Err(at("ticks.csv: rows are not two a tick, west first"));
        }
        let p = P { x: dec(&r[2], 3, "x")?, y: dec(&r[3], 3, "y")?, speed: dec(&r[5], 3, "speed")?, armour: int(&r[7], "armour")?, sees: r[9] == "1" };
        if t == 0 {
            pos.push([p, P { x: 0, y: 0, speed: 0, armour: 0, sees: false }]);
        } else {
            pos.last_mut().unwrap()[1] = p;
        }
    }
    if pos.is_empty() || rows.len() % 2 != 0 {
        return Err(at("ticks.csv: no ticks"));
    }
    let last = pos.len() as i64 - 1;
    let events: Vec<Value> = text_in(dir, &rel("events.jsonl"))?.lines().filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l).map_err(|e| at(&format!("events.jsonl: {e}")))).collect::<Result<_, _>>()?;
    let tank_ix = |v: &Value| TANKS.iter().position(|n| v.as_str() == Some(n));
    let ev_tick = |e: &Value| e["tick"].as_i64().unwrap_or(0);
    // when each tank was destroyed
    let mut end = [last; 2];
    for e in &events {
        if e["type"] == "destroyed" {
            if let Some(t) = tank_ix(&e["tank"]) {
                end[t] = end[t].min(ev_tick(e));
            }
        }
    }
    let map = json_in(dir, &rel("map.json"))?;
    let reload = map["rules"]["reload"].as_i64().ok_or_else(|| at("map.json: rules.reload"))?.max(1);
    let start_armour = map["rules"]["armour"].as_i64().ok_or_else(|| at("map.json: rules.armour"))?;
    let d2 = |t: i64| -> i64 {
        let p = &pos[t.clamp(0, last) as usize];
        let (dx, dy) = (p[0].x - p[1].x, p[0].y - p[1].y);
        dx * dx + dy * dy
    };

    let mut acc = [Acc::default(), Acc::default()];
    for t in 0..2 {
        let a = &mut acc[t];
        a.rounds = 1;
        a.armour_start = start_armour;
        a.armour_left = pos[last as usize][t].armour;
        a.alive_ticks = end[t] + 1;
        a.steps = end[t];
        a.possible = (end[t] + 1 + reload - 1) / reload;
        for i in 0..end[t] as usize {
            let (p, q) = (&pos[i][t], &pos[i + 1][t]);
            a.distance += root((q.x - p.x) * (q.x - p.x) + (q.y - p.y) * (q.y - p.y));
        }
        a.still = (0..=end[t] as usize).filter(|&i| pos[i][t].speed == 0).count() as i64;
    }
    // shells
    let shells = csv_in(dir, &rel("shells.csv"))?;
    let mut shot_no = [0i64; 2];
    let mut first_shot_after: [Option<i64>; 2] = [None; 2];
    let first_sight = events.iter().find(|e| e["type"] == "sight-gained").map(ev_tick);
    let mut shell_info: std::collections::BTreeMap<i64, (i64, i64)> = Default::default(); // shell id -> (owner, shot number)
    // id,owner,fired,x,y,heading,ended,end_x,end_y,how,hit,damage
    let mut shell_rows: Vec<(i64, usize, i64, String)> = vec![];
    for r in &shells {
        if r.len() < 12 {
            return Err(at("shells.csv: a short row"));
        }
        let owner = TANKS.iter().position(|n| *n == r[1]).ok_or_else(|| at("shells.csv: owner"))?;
        shell_rows.push((int(&r[0], "shell id")?, owner, int(&r[2], "fired")?, r[9].clone()));
    }
    shell_rows.sort_by_key(|s| (s.2, s.0));
    for (id, owner, fired, how) in &shell_rows {
        let a = &mut acc[*owner];
        shot_no[*owner] += 1;
        shell_info.insert(*id, (*owner as i64, shot_no[*owner]));
        a.shots += 1;
        match how.as_str() {
            "tank" => a.hits += 1,
            "wall" => a.wall += 1,
            "flying" => a.flying += 1,
            o => return Err(at(&format!("shells.csv: how = {o:?}"))),
        }
        // the state the script saw when it chose to fire: the tick before the shell appeared
        let before = (fired - 1).max(0);
        let d = d2(before);
        let b = band_of(d);
        a.bands[b].shots += 1;
        if how == "tank" {
            a.bands[b].hits += 1;
        }
        a.range_at_shots += root(d);
        if !pos[before.min(last) as usize][0].sees {
            a.blind += 1;
        }
        if let Some(s) = first_sight {
            if *fired > s && first_shot_after[*owner].is_none() {
                first_shot_after[*owner] = Some(fired - s);
            }
        }
    }
    for t in 0..2 {
        if let Some(v) = first_shot_after[t] {
            acc[t].sight_to_shot.push(v);
        }
        acc[t].enemy_shots = acc[1 - t].shots;
        acc[t].enemy_hits = acc[1 - t].hits;
    }
    // events: damage, first hits
    let mut seen_first = [false; 2];
    let mut warnings = [0i64; 2];
    for e in &events {
        match e["type"].as_str().unwrap_or("") {
            "hit" => {
                let (Some(victim), Some(by)) = (tank_ix(&e["tank"]), tank_ix(&e["by"])) else { return Err(at("events.jsonl: a hit without tanks")) };
                let dmg = e["damage"].as_i64().unwrap_or(0);
                acc[by].dealt += dmg;
                acc[victim].taken += dmg;
                if !seen_first[by] {
                    seen_first[by] = true;
                    let shot = e["shell"].as_i64().and_then(|id| shell_info.get(&id)).map_or(0, |s| s.1);
                    acc[by].first_hits.push((ev_tick(e), shot));
                }
            }
            "zone" => {
                if let Some(t) = tank_ix(&e["tank"]) {
                    acc[t].zone += e["damage"].as_i64().unwrap_or(0);
                }
            }
            "warning" => {
                if let Some(t) = tank_ix(&e["tank"]) {
                    warnings[t] += 1;
                }
            }
            _ => {}
        }
    }
    // the scripts: size, ops, errors
    let summary = json_in(dir, &rel("summary.json"))?;
    let orders = csv_in(dir, &rel("orders.csv"))?; // tick,tank,drive,body,turret,fire,ops,outcome
    for t in 0..2 {
        if !scripts[t] {
            continue;
        }
        let bytes = read_bytes(dir, &rel(&format!("scripts/{}.js", TANKS[t])))?;
        let mut s = ScriptAcc { bytes: vec![bytes.len() as i64], lines: vec![String::from_utf8_lossy(&bytes).lines().count() as i64], ..Default::default() };
        for r in orders.iter().filter(|r| r.len() >= 8 && r[1] == TANKS[t]) {
            s.ops.push(int(&r[6], "ops")?);
            if r[7] != "ok" {
                s.not_ok += 1;
            }
        }
        s.ops_max = s.ops.iter().copied().max().unwrap_or(0);
        s.errors = summary["tanks"][TANKS[t]]["errors"].as_i64().unwrap_or(0);
        s.warnings = warnings[t];
        acc[t].script = Some(s);
    }
    let mut shared = Shared { ticks: last + 1, in_sight: pos.iter().filter(|p| p[0].sees).count() as i64, range2: vec![] };
    let both = end[0].min(end[1]);
    shared.range2 = (0..=both).map(d2).collect();
    let [w, e] = acc;
    Ok(RoundCount { tanks: [w, e], shared, ticks: last + 1 })
}

/// Round k: each of its battles counted, and added together. The second value is the round's record folders.
fn count_round(dir: &Path, k: i64, scripts: [bool; 2]) -> Result<(RoundCount, Vec<String>), String> {
    let dirs = crate::viewer::battle_dirs(dir, k)?;
    let mut sum = RoundCount { tanks: [Acc::default(), Acc::default()], shared: Shared::default(), ticks: 0 };
    for (b, rec) in dirs.iter().enumerate() {
        let what = if dirs.len() > 1 { format!("round {k} battle {}", b + 1) } else { format!("round {k}") };
        let one = count_battle(dir, rec, &what, scripts)?;
        for t in 0..2 {
            sum.tanks[t].add(&one.tanks[t]);
        }
        sum.shared.add(&one.shared);
        sum.ticks += one.ticks;
    }
    // the script is the same in every battle of a round: its size once
    for a in &mut sum.tanks {
        if let Some(sc) = &mut a.script {
            sc.bytes.truncate(1);
            sc.lines.truncate(1);
        }
    }
    Ok((sum, dirs))
}

// ---- the sheet's data ----------------------------------------------------------------------------------------

fn round_u(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// One side's phases: time, tokens and money in total and break by break.
fn tape(slot: &str, res: &Value, spec: &Value, names: &(String, Option<String>, String)) -> Value {
    let s = &res["sides"][slot];
    let house = spec["kind"] == "house";
    let mut tokens: std::collections::BTreeMap<String, i64> = Default::default();
    let (mut requests, mut thinking) = (0i64, 0i64);
    let mut phases = vec![];
    // a retry's row holds its phase's total so far: each row counts its own part
    let rows: &[Value] = s["phases"].as_array().map_or(&[], Vec::as_slice);
    let own = crate::breaks::own_ledgers(rows);
    for (p, l) in rows.iter().zip(&own) {
        for (k, v) in l["tokens"].as_object().into_iter().flatten() {
            *tokens.entry(k.clone()).or_default() += v.as_i64().unwrap_or(0);
        }
        requests += round_u(l, "requests");
        thinking += round_u(l, "thinking");
        phases.push(json!({
            "phase": p["phase"], "turn": p["turn"], "ended": p["ended"],
            "time_s": p["time_s"], "usd": l["usd"], "output_tokens": l["tokens"]["output"],
            "check_ok": p["check"]["ok"], "limits_hit": p["limits_hit"],
        }));
    }
    let window = &s["window"];
    json!({
        "slot": slot,
        "name": names.0,
        "model": spec["model"],
        "lane": if house { json!("house bot") } else { spec["lane"].clone() },
        "how": names.2,
        "harness": if house { Value::Null } else { crate::harness::Harness::of_spec(spec).map(|h| h.json()).unwrap_or(Value::Null) },
        "effort": names.1,
        "house": house,
        "label": s["label"],
        "time_s": s["time_s"],
        "tokens": if house { Value::Null } else { json!({"output": tokens.get("output").copied().unwrap_or(0), "input": tokens.get("input").copied().unwrap_or(0), "cache_read": tokens.get("cacheRead").copied().unwrap_or(0), "cache_write": tokens.iter().filter(|(k, _)| k.starts_with("cacheWrite")).map(|(_, v)| *v).sum::<i64>(), "thinking": thinking, "requests": requests}) },
        "usd": s["usd"],
        "window_pct": if window.is_object() { window["pct"].clone() } else { Value::Null },
        "window_match_pct": if window.is_object() { window["match_pct"].clone() } else { Value::Null },
        "window_how": if window.is_object() { window["how"].clone() } else { Value::Null },
        "flags": s["flags"],
        "phases": phases,
    })
}

/// The whole sheet of a finished match, as data.
pub fn sheet_data(dir: &Path) -> Result<Value, String> {
    let m = json_in(dir, "match.json")?;
    let res = json_in(dir, "result.json").map_err(|e| format!("{e} (a sheet is made of a finished match: result.json is missing)"))?;
    let mut specs = vec![];
    let mut names = vec![];
    for slot in ["A", "B"] {
        let spec = crate::harness::side_spec(&res["sides"][slot], &m["sides"][slot]);
        names.push(side_names(&spec));
        specs.push(spec);
    }
    if names[0].0 == names[1].0 {
        for (i, n) in names.iter_mut().enumerate() {
            n.0 = format!("{} ({})", n.0, ["A", "B"][i]);
        }
    }
    let house = [specs[0]["kind"] == "house", specs[1]["kind"] == "house"];
    let mut rounds = vec![];
    let mut battles_played = 0;
    let mut total = [Acc::default(), Acc::default()];
    let mut total_shared = Shared::default();
    let mut prev_script: [Option<Vec<u8>>; 2] = [None, None];
    let mut breaks = vec![];
    let slots = ["A", "B"];
    let empty = vec![];
    for r in res["rounds"].as_array().unwrap_or(&empty) {
        let k = round_u(r, "round");
        let west = usize::from(r["west"] == "B");
        // west/east -> A/B
        let scripts = |i: usize| !house[if i == 0 { west } else { 1 - west }];
        let (rc, dirs) = count_round(dir, k, [scripts(0), scripts(1)])?;
        let one = dirs.len() == 1;
        // a round of one battle in the new record keeps its ending in battles[0], not at the top
        let ending = |key: &str| if r[key].is_null() && one { r["battles"][0][key].clone() } else { r[key].clone() };
        battles_played += dirs.len();
        let mut by_slot: [Acc; 2] = [Acc::default(), Acc::default()];
        for (t, a) in rc.tanks.into_iter().enumerate() {
            by_slot[if t == 0 { west } else { 1 - west }] = a;
        }
        total_shared.add(&rc.shared);
        let mut brk = json!({});
        for i in 0..2 {
            total[i].add(&by_slot[i]);
            if house[i] {
                continue;
            }
            let tank = if i == west { "west" } else { "east" };
            let now = read_bytes(dir, &format!("{}/scripts/{tank}.js", dirs[0]))?;
            // a break is counted when the side had one: a side whose records were refused (or that was cut for its disk)
            // gets no more breaks, and the script it plays then is the runner's empty one, not its own edit
            let had_break = k > 1 && res["sides"][slots[i]]["phases"].as_array().into_iter().flatten().any(|p| p["phase"] == format!("break-{}", k - 1).as_str());
            if had_break {
                let phase = format!("break-{}", k - 1);
                let kept_flag = res["sides"][slots[i]]["flags"].as_array().into_iter().flatten().filter_map(Value::as_str).find_map(|f| f.strip_prefix(&format!("{phase}: kept the previous script")).map(|w| w.trim().trim_matches(|c| c == '(' || c == ')').to_string()));
                let old = prev_script[i].clone().unwrap_or_default();
                let same = sha_hex(&old) == sha_hex(&now);
                let (plus, minus) = lines_changed(&String::from_utf8_lossy(&old), &String::from_utf8_lossy(&now));
                let note = read_text_lines(dir, &format!("sides/{}/work/notes/round-{}.md", slots[i], k - 1));
                let ph: Vec<&Value> = res["sides"][slots[i]]["phases"].as_array().into_iter().flatten().filter(|p| p["phase"] == phase.as_str()).collect();
                // the break's own turn ended with the runner taking the script away (its disk cap, or a refused write into
                // home/): the next round's script is the pack's empty one, which the side didn't write
                let forced = ph.iter().any(|p| matches!(p["ended"].as_str(), Some("disk-cap" | "home-refused")));
                let secs: f64 = ph.iter().map(|p| p["time_s"].as_f64().unwrap_or(0.0)).sum();
                // a retry shares its phase's ledger: the phase's money is its last row's
                let usd: f64 = ph.last().and_then(|p| p["ledger"]["usd"].as_f64()).unwrap_or(0.0);
                brk[slots[i]] = json!({
                    "break": k - 1, "changed": !same, "plus": if same { 0 } else { plus }, "minus": if same { 0 } else { minus },
                    "hand_in_failed": kept_flag.is_some(), "failed_why": kept_flag.filter(|w| !w.is_empty()),
                    "note": note, "time_s": rnd(secs, 1), "usd": rnd(usd, 4),
                });
                if forced {
                    // only a forced break has the key, so the sheet of any other match keeps its bytes
                    brk[slots[i]]["forced"] = json!(true);
                    brk[slots[i]]["changed"] = json!(false);
                    brk[slots[i]]["plus"] = json!(0);
                    brk[slots[i]]["minus"] = json!(0);
                }
                breaks.push((i, k - 1, brk[slots[i]].clone()));
            }
            prev_script[i] = Some(now);
        }
        let mut rd = json!({
            "round": k, "west": r["west"], "winner": r["winner"], "how": ending("how"), "ticks": rc.ticks,
            "margin": ending("margin"), "armour": ending("armour"),
            "A": by_slot[0].json(one), "B": by_slot[1].json(one), "shared": rc.shared.json(),
        });
        if !one {
            // the battles' results as result.json has them, and the round's points
            rd["battles"] = json!(r["battles"].as_array().into_iter().flatten().map(|b| json!({"battle": b["battle"], "winner": b["winner"], "how": b["how"], "ticks": b["ticks"], "margin": b["margin"]})).collect::<Vec<_>>());
            // as numbers (result.json writes them as text, "1.5")
            let pts = |slot: &str| crate::viewer::points_halves(&r["points"][slot]).map_or(Value::Null, |h| if h % 2 == 0 { json!(h / 2) } else { json!(h as f64 / 2.0) });
            rd["points"] = json!({"A": pts("A"), "B": pts("B")});
        }
        rd["breaks_before"] = brk;
        rounds.push(rd);
    }
    let mut match_block = json!({"A": total[0].json(false), "B": total[1].json(false), "shared": total_shared.json()});
    // the script, over the match: what each break did
    for i in 0..2 {
        if house[i] {
            continue;
        }
        let mine: Vec<&Value> = breaks.iter().filter(|b| b.0 == i).map(|b| &b.2).collect();
        let changed = mine.iter().filter(|b| b["changed"] == true).count();
        let forced = mine.iter().filter(|b| b["forced"] == true).count();
        let failed = mine.iter().filter(|b| b["hand_in_failed"] == true).count();
        let (plus, minus): (i64, i64) = mine.iter().fold((0, 0), |(p, m), b| (p + round_u(b, "plus"), m + round_u(b, "minus")));
        match_block[slots[i]]["script"]["breaks"] = json!({"breaks": mine.len(), "changed": changed, "kept": mine.len() - changed - forced, "hand_in_failed": failed, "lines_added": plus, "lines_removed": minus});
        if forced > 0 {
            match_block[slots[i]]["script"]["breaks"]["forced"] = json!(forced);
        }
    }
    let score = |s: &str| res["score"].get(s).and_then(Value::as_i64).unwrap_or(0);
    let mut sides = JMap::new();
    for (i, slot) in slots.iter().enumerate() {
        let mut t = tape(slot, &res, &specs[i], &names[i]);
        if !house[i] {
            t["breaks"] = json!(crate::breaks::side(dir, slot, &res));
        }
        sides.insert((*slot).into(), t);
    }
    let mut sheet = json!({
        "format": FORMAT,
        "id": res.get("id").or(m.get("id")).cloned().unwrap_or(Value::Null),
        "deal": m["deal"].get("name").cloned().unwrap_or(Value::Null),
        "created": m.get("created").cloned().unwrap_or(Value::Null),
        "ended": res.get("ended").cloned().unwrap_or(Value::Null),
        "label": res.get("label").cloned().unwrap_or(Value::Null),
        "error": res.get("error").cloned().unwrap_or(Value::Null),
        "score": {"A": score("A"), "B": score("B"), "line": res.get("score_line").cloned().unwrap_or(Value::Null)},
        "winner": res.get("winner").cloned().unwrap_or(Value::Null),
        "rounds_played": rounds.len(),
        "battles_played": battles_played,
        "sides": Value::Object(sides),
        "match": match_block,
        "rounds": rounds,
        "left_out": LEFT_OUT.iter().map(|(what, why)| json!({"what": what, "why": why})).collect::<Vec<_>>(),
        "glossary": GLOSSARY.iter().map(|(key, name, text)| json!({"key": key, "name": name, "text": text})).collect::<Vec<_>>(),
        "bands": {"close_below_tiles": CLOSE / 1000, "mid_below_tiles": MID / 1000},
    });
    // only a stopped match has it (a signal to the runner), so the sheet of any other match keeps its bytes
    if let Some(st) = res.get("stopped").filter(|v| v.is_object()) {
        sheet["stopped"] = st.clone();
    }
    Ok(sheet)
}

/// The first two lines of a break note, or null when the side wrote none.
fn read_text_lines(dir: &Path, rel: &str) -> Value {
    match read_host_text(dir, rel, 64 * 1024) {
        Ok(t) if !t.trim().is_empty() => json!(first_two_lines(&t)),
        _ => Value::Null,
    }
}

// ---- the page ------------------------------------------------------------------------------------------------

fn num(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn fl(v: &Value, places: usize) -> String {
    v.as_f64().map_or("—".into(), |x| format!("{x:.places$}"))
}

fn pc(v: &Value) -> String {
    v.as_f64().map_or("—".into(), |x| format!("{x:.1}%"))
}

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

/// One row of the fight card: a caption in the middle, the two values to its sides, and optionally a bar each.
fn row(key: &str, a: &str, b: &str, bars: Option<(Option<f64>, Option<f64>)>) -> String {
    let bar = |side: &str, v: Option<f64>| match (bars, v) {
        (Some(_), Some(p)) => format!("<span class=\"bar\"><i class=\"{side}\" style=\"width:{:.1}%\"></i></span>", p.clamp(0.0, 100.0)),
        (Some(_), None) => "<span class=\"bar\"></span>".to_string(),
        _ => String::new(),
    };
    let (ba, bb) = bars.unwrap_or((None, None));
    format!(
        "<div class=\"row\"><div class=\"cap\">{}</div><div class=\"vals\"><div class=\"va\"><span class=\"v\">{a}</span>{}</div><div class=\"vb\"><span class=\"v\">{b}</span>{}</div></div></div>\n",
        html_escape(gloss(key)),
        bar("a", ba),
        bar("b", bb)
    )
}

/// Ops as a readable number with its unit: `812 ops`, `26.0 k ops`, `41.9 M ops` (a whole number of ops or a median of two).
fn ops_text(v: &Value) -> String {
    let Some(x) = v.as_f64() else { return "—".to_string() };
    if x < 1_000.0 {
        format!("{} ops", x.round() as i64)
    } else if x < 1_000_000.0 {
        format!("{:.1} k ops", x / 1_000.0)
    } else {
        format!("{:.1} M ops", x / 1_000_000.0)
    }
}

fn row2(key: &str, a: String, b: String) -> String {
    row(key, &a, &b, None)
}

/// A value on its own line under the caption, for a number both tanks share.
fn row_shared(key: &str, v: &str) -> String {
    format!("<div class=\"row\"><div class=\"cap\">{}</div><div class=\"vals one\"><div class=\"vc\"><span class=\"v\">{v}</span></div></div></div>\n", html_escape(gloss(key)))
}

/// The sections for one block (the match, or one round): `a` and `b` are the two sides' numbers, `sh` the shared ones.
/// `whole`: the numbers are of several battles (the match, or a round of several battles).
fn block(a: &Value, b: &Value, sh: &Value, whole: bool, out: &mut String) {
    let both = |f: &dyn Fn(&Value) -> String| (f(a), f(b));
    let sec = |out: &mut String, name: &str| out.push_str(&format!("<h3>{name}</h3>\n"));
    sec(out, "Shooting");
    let (sa, sb) = (&a["shooting"], &b["shooting"]);
    out.push_str(&row("shots", &num(i(&sa["shots"])), &num(i(&sb["shots"])), None));
    out.push_str(&row("hits", &num(i(&sa["hits"])), &num(i(&sb["hits"])), None));
    out.push_str(&row("accuracy", &pc(&sa["accuracy_pct"]), &pc(&sb["accuracy_pct"]), Some((sa["accuracy_pct"].as_f64(), sb["accuracy_pct"].as_f64()))));
    for (band, label) in [("close", "close, under 8 tiles"), ("mid", "mid, 8 to 16 tiles"), ("far", "far, 16 tiles or more")] {
        let f = |s: &Value| {
            let x = &s["by_range"][band];
            if i(&x["shots"]) == 0 { "—".to_string() } else { format!("{} of {}<small>{}</small>", i(&x["hits"]), i(&x["shots"]), pc(&x["accuracy_pct"])) }
        };
        let (va, vb) = both(&|v| f(&v["shooting"]));
        out.push_str(&format!("<div class=\"row sub\"><div class=\"cap\">{} · {label}</div><div class=\"vals\"><div class=\"va\"><span class=\"v\">{va}</span></div><div class=\"vb\"><span class=\"v\">{vb}</span></div></div></div>\n", html_escape(gloss("bands"))));
    }
    out.push_str(&row2("wall", format!("{}<small>{} more still in the air at the end</small>", i(&sa["walls"]), i(&sa["flying"])), format!("{}<small>{} more still in the air at the end</small>", i(&sb["walls"]), i(&sb["flying"]))));
    out.push_str(&row2("blind", num(i(&sa["out_of_sight"])), num(i(&sb["out_of_sight"]))));
    let rounds = i(&a["rounds"]);
    let fh = |s: &Value| {
        let f = &s["first_hit"];
        if whole {
            if f["mean_tick"].is_null() { "no hit".to_string() } else { format!("tick {}<small>mean of {} of {rounds} battles</small>", fl(&f["mean_tick"], 0), i(&f["rounds_with_a_hit"])) }
        } else if f.is_null() {
            "no hit".to_string()
        } else {
            format!("tick {}<small>{} · shot {}</small>", i(&f["tick"]), f["clock"].as_str().unwrap_or(""), i(&f["shot"]))
        }
    };
    out.push_str(&row2("first_hit", fh(sa), fh(sb)));

    sec(out, "Damage");
    let (da, db) = (&a["damage"], &b["damage"]);
    // damage and armour are in armour points (pack/RULES.md: 140 armour, 10 armour a hit)
    out.push_str(&row2("dealt", format!("{} armour", num(i(&da["dealt"]))), format!("{} armour", num(i(&db["dealt"])))));
    out.push_str(&row2("taken", format!("{} armour<small>and zone {}</small>", num(i(&da["taken"])), num(i(&da["zone"]))), format!("{} armour<small>and zone {}</small>", num(i(&db["taken"])), num(i(&db["zone"])))));
    let left = |d: &Value| format!("{} of {} armour", num(i(&d["armour_left"])), num(i(&d["armour_start"])));
    let share = |d: &Value| pct(i(&d["armour_left"]), i(&d["armour_start"]));
    out.push_str(&row("armour", &left(da), &left(db), Some((share(da), share(db)))));

    sec(out, "Defence");
    let (ea, eb) = (&a["defence"], &b["defence"]);
    out.push_str(&row("enemy_accuracy", &format!("{}<small>{} of {}</small>", pc(&ea["enemy_accuracy_pct"]), i(&ea["enemy_hits"]), i(&ea["enemy_shots"])), &format!("{}<small>{} of {}</small>", pc(&eb["enemy_accuracy_pct"]), i(&eb["enemy_hits"]), i(&eb["enemy_shots"])), Some((ea["enemy_accuracy_pct"].as_f64(), eb["enemy_accuracy_pct"].as_f64()))));
    out.push_str(&row2("zone", format!("{} armour", num(i(&ea["zone_damage"]))), format!("{} armour", num(i(&eb["zone_damage"])))));
    out.push_str(&row_shared("sight", &format!("{} of {} ticks · {}", num(i(&sh["in_sight_ticks"])), num(i(&sh["ticks"])), pc(&sh["in_sight_pct"]))));

    sec(out, "Movement and range");
    let (ma, mb) = (&a["movement"], &b["movement"]);
    out.push_str(&row2("distance", format!("{} tiles", fl(&ma["distance_tiles"], 1)), format!("{} tiles", fl(&mb["distance_tiles"], 1))));
    out.push_str(&row2("speed", format!("{} tiles/s", fl(&ma["avg_speed_tiles_per_s"], 2)), format!("{} tiles/s", fl(&mb["avg_speed_tiles_per_s"], 2))));
    out.push_str(&row("still", &format!("{}<small>ticks · {}</small>", num(i(&ma["still_ticks"])), pc(&ma["still_pct"])), &format!("{}<small>ticks · {}</small>", num(i(&mb["still_ticks"])), pc(&mb["still_pct"])), Some((ma["still_pct"].as_f64(), mb["still_pct"].as_f64()))));
    let r = &sh["range"];
    out.push_str(&row_shared("range", &format!("average {} · median {} tiles<small>under 8 tiles: {} ticks, {}</small>", fl(&r["avg_tiles"], 1), fl(&r["median_tiles"], 1), num(i(&r["close_ticks"])), pc(&r["close_pct"]))));
    out.push_str(&row2("range_shots", format!("{} tiles", fl(&sa["range_at_shots_tiles"], 1)), format!("{} tiles", fl(&sb["range_at_shots_tiles"], 1))));

    sec(out, "Tempo");
    let (ta, tb) = (&a["tempo"], &b["tempo"]);
    let stl = |t: &Value| {
        let s = &t["sight_to_first_shot_ticks"];
        if whole {
            if s["mean"].is_null() { "—".to_string() } else { format!("{} ticks<small>mean of {} battles</small>", fl(&s["mean"], 1), i(&s["rounds"])) }
        } else {
            s.as_i64().map_or("—".to_string(), |v| format!("{v} ticks"))
        }
    };
    out.push_str(&row2("sight_to_shot", stl(ta), stl(tb)));
    let ru = |t: &Value, s: &Value| format!("{} of {}<small>{}</small>", i(&s["shots"]), i(&t["shots_possible"]), pc(&t["reload_use_pct"]));
    out.push_str(&row("reload", &ru(ta, sa), &ru(tb, sb), Some((ta["reload_use_pct"].as_f64(), tb["reload_use_pct"].as_f64()))));

    let (xa, xb) = (&a["script"], &b["script"]);
    if !xa.is_null() || !xb.is_null() {
        sec(out, "The script");
        let size = |x: &Value| {
            if x.is_null() {
                "house bot".to_string()
            } else if whole {
                let v: Vec<i64> = x["bytes"].as_array().into_iter().flatten().map(i).collect();
                let l: Vec<i64> = x["lines"].as_array().into_iter().flatten().map(i).collect();
                match (v.first(), v.last(), l.last()) {
                    (Some(_), Some(e), Some(ll)) if v.len() == 1 => format!("{} bytes<small>{} lines</small>", num(*e), num(*ll)),
                    (Some(f), Some(e), Some(ll)) => format!("{} bytes<small>round 1: {} bytes · last: {} lines</small>", num(*e), num(*f), num(*ll)),
                    _ => "—".into(),
                }
            } else {
                format!("{} bytes<small>{} lines</small>", num(i(&x["bytes"])), num(i(&x["lines"])))
            }
        };
        out.push_str(&row2("script_size", size(xa), size(xb)));
        let ops = |x: &Value| if x.is_null() { "—".to_string() } else { format!("median {}<small>most {} in one tick</small>", ops_text(&x["ops_median"]), ops_text(&x["ops_max"])) };
        out.push_str(&row2("ops", ops(xa), ops(xb)));
        let errs = |x: &Value| {
            if x.is_null() { "—".to_string() } else { format!("{} errors<small>{} ignored orders · {} ticks without orders</small>", num(i(&x["errors"])), num(i(&x["ignored_orders"])), num(i(&x["ticks_without_orders"]))) }
        };
        out.push_str(&row2("errors", errs(xa), errs(xb)));
        if whole {
            let br = |x: &Value| {
                let b = &x["breaks"];
                if x.is_null() || b.is_null() { "—".to_string() } else { format!("changed at {} of {} breaks<small>+{} −{} lines{}{}</small>", i(&b["changed"]), i(&b["breaks"]), num(i(&b["lines_added"])), num(i(&b["lines_removed"])), if i(&b["hand_in_failed"]) > 0 { format!(" · {} hand-ins failed", i(&b["hand_in_failed"])) } else { String::new() }, if i(&b["forced"]) > 0 { format!(" · {} scripts taken away by the runner", i(&b["forced"])) } else { String::new() }) }
            };
            out.push_str(&row2("script_change", br(xa), br(xb)));
        }
    }
}

fn cap_name(d: &Value, s: usize) -> (String, String) {
    let n = &d["sides"][["A", "B"][s]];
    (html_escape(n["name"].as_str().unwrap_or("")), ["a", "b"][s].to_string())
}

fn card_head(d: &Value) -> String {
    let (na, _) = cap_name(d, 0);
    let (nb, _) = cap_name(d, 1);
    format!("<div class=\"duo\"><div class=\"who a\"><span class=\"dot a\"></span><b>{na}</b></div><div class=\"who b\"><b>{nb}</b><span class=\"dot b\"></span></div></div>\n")
}

fn tape_html(d: &Value) -> String {
    let s = |x: &str| &d["sides"][x];
    let mut o = String::from("<section class=\"card\"><h2>Tale of the tape</h2>\n");
    o.push_str(&card_head(d));
    let (a, b) = (s("A"), s("B"));
    let t = |k: &str| (a[k].as_str().unwrap_or("—").to_string(), b[k].as_str().unwrap_or("—").to_string());
    let (la, lb) = t("lane");
    let ef = |x: &Value| x["effort"].as_str().map_or("—".to_string(), html_escape);
    let simple = |label: &str, va: String, vb: String| format!("<div class=\"row\"><div class=\"cap\">{label}</div><div class=\"vals\"><div class=\"va\"><span class=\"v\">{va}</span></div><div class=\"vb\"><span class=\"v\">{vb}</span></div></div></div>\n");
    o.push_str(&simple("Model", html_escape(a["model"].as_str().unwrap_or(a["name"].as_str().unwrap_or(""))), html_escape(b["model"].as_str().unwrap_or(b["name"].as_str().unwrap_or("")))));
    let hn = |x: &Value| -> String {
        let h = &x["harness"];
        if h.is_null() {
            return "—".to_string();
        }
        let mut t = html_escape(h["label"].as_str().unwrap_or(""));
        if let (Some(seen), Some(v)) = (h["seen"].as_str(), h["version"].as_str()) {
            if !v.is_empty() && seen != v {
                t += &format!("<small>the lane declares {}</small>", html_escape(v));
            }
        }
        if h["inferred"] == true {
            t += "<small>worked out from the lane</small>";
        }
        t
    };
    o.push_str(&row2("harness", hn(a), hn(b)));
    o.push_str(&simple("Lane", html_escape(&la), html_escape(&lb)));
    o.push_str(&simple("Effort", ef(a), ef(b)));
    let flags = |x: &Value| -> String {
        let f: Vec<String> = x["flags"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|f| format!("<span class=\"flag\">{}</span>", html_escape(f))).collect();
        if x["house"] == true { "—".to_string() } else if f.is_empty() { "none".to_string() } else { f.join("<br>") }
    };
    o.push_str(&row2("flags", flags(a), flags(b)));
    let secs = |x: &Value| if x["house"] == true { "—".to_string() } else { let v = x["time_s"].as_f64().unwrap_or(0.0); format!("{}:{:02} ({} s)", (v / 60.0) as i64, (v as i64) % 60, num(v.round() as i64)) };
    o.push_str(&row2("time", secs(a), secs(b)));
    let tok = |x: &Value| {
        let t = &x["tokens"];
        if t.is_null() { "—".to_string() } else { format!("{} out<small>{} in · {} cache read</small>", num(i(&t["output"])), num(i(&t["input"])), num(i(&t["cache_read"]))) }
    };
    o.push_str(&row2("tokens", tok(a), tok(b)));
    let usd = |x: &Value| if x["house"] == true { "—".to_string() } else { format!("${:.2}", x["usd"].as_f64().unwrap_or(0.0)) };
    o.push_str(&row2("cost", usd(a), usd(b)));
    let win = |x: &Value| x["window_pct"].as_f64().map_or("—".to_string(), |p| format!("{p:.1}%<small>of the plan window</small>"));
    o.push_str(&row2("window", win(a), win(b)));
    if let Some(m) = a["window_match_pct"].as_f64().or_else(|| b["window_match_pct"].as_f64()) {
        o.push_str(&row_shared("window_match", &format!("{m:.1}%<small>of the plan window, both sides</small>")));
    }
    o.push_str("</section>\n");
    o
}

fn side_label(d: &Value, slot: &str) -> String {
    html_escape(d["sides"][slot]["name"].as_str().unwrap_or(slot))
}

fn round_title(d: &Value, r: &Value) -> String {
    let who = match r["winner"].as_str() {
        Some(w) => format!("{} won", side_label(d, w)),
        None => "a draw".to_string(),
    };
    if r["battles"].is_array() {
        let p = |s: &str| crate::viewer::points_halves(&r["points"][s]).map_or("—".to_string(), crate::viewer::points_text);
        return format!("Round {} · {who} · {} – {} on battle points", i(&r["round"]), p("A"), p("B"));
    }
    format!("Round {} · {}", i(&r["round"]), ending_words(&who, r["how"].as_str().unwrap_or(""), i(&r["ticks"])))
}

/// How a battle or a round of one battle ended, in plain words: "Opus 5.5 won on armour at the time limit (1:30.0)".
/// `who` is "X won" or "a draw". `how` is the engine's word (destroyed, both-destroyed, time).
fn ending_words(who: &str, how: &str, ticks: i64) -> String {
    let at = crate::fmt::clock(ticks as u32);
    match (who, how) {
        ("a draw", "both-destroyed") => format!("a draw, both tanks destroyed ({at})"),
        ("a draw", "time") => format!("a draw on armour at the time limit ({at})"),
        (_, "destroyed") => format!("{who} by destroying the enemy ({at})"),
        (_, "time") => format!("{who} on armour at the time limit ({at})"),
        _ => format!("{who} · {} · {at}", html_escape(how)),
    }
}

fn dur_words(s: f64) -> String {
    let s = s.max(0.0).round() as i64;
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A kind of activity (breaks::KINDS) in a few words, for the note on a row of What it did.
fn kind_short(key: &str) -> &'static str {
    match key {
        "selfplay" => "self-play",
        "practice" => "practice battles",
        "ghost" => "ghost battles",
        "own_code" => "its own code",
        "test" => "tests",
        "edit" => "edits",
        "record" => "the record",
        "files" => "reading files",
        "save" => "saving copies",
        "notes" => "notes",
        "budget" => "budget",
        "wait" => "waiting",
        _ => "other",
    }
}

/// "Context: 6,512 → 77,020 tokens over 46 requests · no compactions · no trims": what the side's conversation grew to
/// (the neutral harness design 5.3), or None when the ledger had no request with tokens.
fn context_line(ph: &Value) -> Option<String> {
    let c = &ph["context"];
    let (first, last) = (c["first"].as_u64()?, c["last"].as_u64()?);
    let count = |n: i64, what: &str| if n == 0 { format!("no {what}s") } else { format!("{n} {what}{}", if n == 1 { "" } else { "s" }) };
    Some(format!(
        "{}: {} → {} tokens over {} request{} · {} · {}",
        gloss("context"),
        num(first as i64),
        num(last as i64),
        i(&c["requests"]),
        if i(&c["requests"]) == 1 { "" } else { "s" },
        count(i(&ph["compactions"]), "compaction"),
        count(i(&ph["trims"]), "trim")
    ))
}

/// One side's entry of one phase in the Breaks card.
fn story_html(d: &Value, slot: &str, n: usize, ph: &Value, change: Option<&Value>) -> String {
    let mut o = String::new();
    let usd = ph["usd"].as_f64().map_or("—".to_string(), |u| format!("${u:.2}"));
    let out = ph["tokens"]["output"].as_i64().map_or("—".to_string(), num);
    let script = &ph["script"];
    let what = match change {
        Some(b) if b["forced"] == true => "the runner took its script away (its own failure)".to_string(),
        Some(b) if b["hand_in_failed"] == true => format!("kept the old script, the hand-in failed{}", b["failed_why"].as_str().map_or(String::new(), |w| format!(" ({})", html_escape(w)))),
        Some(b) if b["changed"] == true => format!("changed the script · +{} −{} lines", i(&b["plus"]), i(&b["minus"])),
        Some(_) => "kept the script".to_string(),
        None if ph["phase"] == "build" => script["lines"].as_i64().map_or("no script".to_string(), |l| format!("{} lines", num(l))),
        None if script["changed"] == true => format!("+{} −{} lines", i(&script["lines_added"]), i(&script["lines_removed"])),
        None => "no change".to_string(),
    };
    let turn = if ph["turn"] == "retry" { " · retry" } else { "" };
    o.push_str(&format!(
        "<div class=\"brk\"><div class=\"who {c}\"><span class=\"dot {c}\"></span><b>{}</b><span class=\"mono t2\">{} · {out} out · {usd}{turn} · {what}</span></div>\n",
        side_label(d, slot),
        dur_words(ph["time_s"].as_f64().unwrap_or(0.0)),
        c = ["a", "b"][n]
    ));
    o.push_str(&format!("<p class=\"story\">{}</p>\n", html_escape(ph["story"].as_str().unwrap_or(""))));
    if let Some(ctx) = context_line(ph) {
        o.push_str(&format!("<p class=\"small t3\">{ctx}</p>\n"));
    }
    if ph["round_before"].is_i64() && ph["turn"] != "retry" {
        let nt = &ph["note"];
        if nt.is_null() {
            o.push_str("<p class=\"q t3\">No note.</p>\n");
        } else {
            let over = if nt["over_cap"] == true { format!(" · <span class=\"flag\">over {} words</span>", crate::breaks::NOTE_WORDS_MAX) } else { String::new() };
            o.push_str(&format!("<p class=\"q\">“{}”</p><p class=\"nw t3\">its note · {} words{over}</p>\n", html_escape(nt["text"].as_str().unwrap_or("")), i(&nt["words"])));
        }
    }
    // what it did, kind by kind
    let kinds = ph["kinds"].as_array().cloned().unwrap_or_default();
    if !kinds.is_empty() {
        o.push_str("<details class=\"act\"><summary>What it did</summary>\n<table>");
        o.push_str("<tr><th>Kind</th><th>calls</th><th>time</th></tr>");
        for k in &kinds {
            let t = k["time_s"].as_f64().map_or("—".to_string(), dur_words);
            // calls of this kind whose time is on another kind's row (a call's time is never split)
            let under: Vec<(String, i64)> = k["timed_under"].as_object().map(|m| m.iter().map(|(key, n)| (kind_short(key).to_string(), n.as_i64().unwrap_or(0))).collect()).unwrap_or_default();
            let note = if under.is_empty() {
                String::new()
            } else {
                let n: i64 = under.iter().map(|x| x.1).sum();
                let list = under.iter().map(|(name, c)| format!("{name} ({c})")).collect::<Vec<_>>().join(", ");
                format!("<small>{n} {} timed under {list}</small>", if n == 1 { "call" } else { "calls" })
            };
            o.push_str(&format!("<tr><td>{}{note}</td><td>{}</td><td>{t}</td></tr>", html_escape(k["name"].as_str().unwrap_or("")), i(&k["calls"])));
        }
        if let Some(t) = ph["thinking_s"].as_f64() {
            o.push_str(&format!("<tr><td>{}</td><td></td><td>{}</td></tr>", html_escape(gloss("thinking")), dur_words(t)));
        }
        o.push_str("</table>\n");
        let b = &ph["battles"];
        let list = |key: &str| -> String {
            let mut v: Vec<(String, i64)> = b[key].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0))).collect()).unwrap_or_default();
            v.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
            v.iter().map(|(k, n)| format!("{} × {}", num(*n), html_escape(k))).collect::<Vec<_>>().join(", ")
        };
        let mut facts = vec![];
        for (key, label) in [("house", "Practice"), ("files", "Self-play"), ("ghost", "Ghost")] {
            let l = list(key);
            if !l.is_empty() {
                facts.push(format!("<b>{label}</b> {l}"));
            }
        }
        if i(&b["total"]) > 0 {
            facts.push(format!("<span class=\"t3\">battles counted from the {}</span>", html_escape(ph["battles_from"].as_str().unwrap_or(""))));
        }
        let oc = &ph["own_code"];
        let wrote: Vec<String> = oc["wrote"].as_array().into_iter().flatten().filter_map(Value::as_str).map(html_escape).collect();
        if !wrote.is_empty() {
            facts.push(format!("<b>Wrote</b> <span class=\"mono\">{}</span>", wrote.join(", ")));
        }
        let ran: Vec<String> = oc["ran"].as_array().into_iter().flatten().map(|r| format!("{} × {}", i(&r["runs"]), html_escape(r["file"].as_str().unwrap_or("")))).collect();
        if !ran.is_empty() {
            facts.push(format!("<b>Ran</b> <span class=\"mono\">{}</span>", ran.join(", ")));
        }
        if i(&ph["edits"]) > 0 {
            facts.push(format!("<b>Edits to tank.js</b> {}", i(&ph["edits"])));
        }
        let saved: Vec<String> = ph["saved"].as_array().into_iter().flatten().filter_map(Value::as_str).map(html_escape).collect();
        if !saved.is_empty() {
            facts.push(format!("<b>Saved</b> <span class=\"mono\">{}</span>", saved.join(", ")));
        }
        let other: Vec<String> = ph["other"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| format!("<li class=\"mono\">{}</li>", html_escape(c))).collect();
        for f in facts {
            o.push_str(&format!("<p class=\"small\">{f}</p>\n"));
        }
        if !other.is_empty() {
            o.push_str(&format!("<p class=\"small\"><b>Other</b></p><ul>{}</ul>\n", other.join("")));
        }
        o.push_str("</details>\n");
    }
    o.push_str("</div>\n");
    o
}

fn breaks_html(d: &Value) -> String {
    let rounds = d["rounds"].as_array().cloned().unwrap_or_default();
    let mut body = String::new();
    // the phases in order: the build, then break 1, 2, ... (a retry beside its phase)
    let mut names: Vec<String> = vec![];
    for slot in ["A", "B"] {
        for p in d["sides"][slot]["breaks"].as_array().into_iter().flatten() {
            let n = p["phase"].as_str().unwrap_or("").to_string();
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    let key = |n: &String| if n == "build" { 0 } else { n.strip_prefix("break-").and_then(|k| k.parse::<i64>().ok()).unwrap_or(9999) + 1 };
    names.sort_by_key(key);
    for name in &names {
        let k = name.strip_prefix("break-").and_then(|k| k.parse::<i64>().ok());
        body.push_str(&match k {
            Some(k) => format!("<h3>Break {k}, after round {k}</h3>\n"),
            None if name == "build" => "<h3>The build</h3>\n".to_string(),
            None => format!("<h3>{}</h3>\n", html_escape(name)),
        });
        for (n, slot) in ["A", "B"].iter().enumerate() {
            let change = k.and_then(|k| rounds.iter().find(|r| i(&r["round"]) == k + 1)).map(|r| &r["breaks_before"][slot]).filter(|v| !v.is_null());
            for ph in d["sides"][slot]["breaks"].as_array().into_iter().flatten().filter(|p| p["phase"] == name.as_str()) {
                body.push_str(&story_html(d, slot, n, ph, if ph["turn"] == "retry" { None } else { change }));
            }
        }
    }
    if names.is_empty() {
        return String::new();
    }
    format!(
        "<section class=\"card\" id=\"breaks\"><h2>The breaks</h2>\n<p class=\"t3 small\">{}</p>\n{body}</section>\n",
        "Per side, the build and each break: what it did, in one line read from its own tool calls; its own note; and the phase's working time, output tokens and cost. The glossary says how each part is counted (Break story, What it did, Thinking between calls)."
    )
}

/// The sheet's page.
pub fn sheet_page(d: &Value, replay_link: Option<&str>) -> String {
    let (na, nb) = (side_label(d, "A"), side_label(d, "B"));
    let title = format!("{} vs {} · stat sheet · Battle Bench", d["sides"]["A"]["name"].as_str().unwrap_or("A"), d["sides"]["B"]["name"].as_str().unwrap_or("B"));
    let mut body = String::new();
    // header
    body.push_str(&format!("<header class=\"top\"><span class=\"markstar\" aria-hidden=\"true\">✦</span><b>Battle Bench</b><span class=\"meta\">stat sheet · {}</span>", html_escape(d["id"].as_str().unwrap_or(""))));
    if let Some(l) = replay_link {
        body.push_str(&format!("<a class=\"pill\" href=\"{}\">Replay</a>", html_escape(l)));
    }
    body.push_str("</header>\n");
    // the score, small
    body.push_str(&format!(
        "<p class=\"score small t3\">Score {na} {} : {} {nb} · {}{}</p>\n",
        i(&d["score"]["A"]),
        i(&d["score"]["B"]),
        html_escape(d["label"].as_str().unwrap_or("")),
        if d["error"].is_string() { format!(" · {}", html_escape(d["error"].as_str().unwrap_or(""))) } else { String::new() }
    ));
    if let Some(w) = crate::viewer::stopped_words(&d["stopped"], ["A", "B"].map(|s| d["sides"][s]["name"].as_str().unwrap_or(s))) {
        body.push_str(&format!("<section class=\"card\" id=\"stopped\"><h2>Stopped</h2><p class=\"t2\">{}</p></section>\n", html_escape(&w)));
    }
    body.push_str(&tape_html(d));
    if d["rounds_played"].as_i64().unwrap_or(0) == 0 {
        body.push_str("<section class=\"card\"><h2>No rounds were played</h2><p class=\"t2\">There is nothing to measure.</p></section>\n");
    } else {
        let played = if i(&d["battles_played"]) > i(&d["rounds_played"]) { format!("{} rounds, {} battles", i(&d["rounds_played"]), i(&d["battles_played"])) } else { format!("{} rounds", i(&d["rounds_played"])) };
        body.push_str(&format!("<section class=\"card\"><h2>The whole match</h2>\n<p class=\"t3 small\">{played}. Counts are added over the battles; ratios are made from the added counts. A tick is 1/20 of a second: see <a href=\"#glossary\">Time in the glossary</a> at the bottom of the page.</p>\n"));
        body.push_str(&card_head(d));
        block(&d["match"]["A"], &d["match"]["B"], &d["match"]["shared"], true, &mut body);
        body.push_str("</section>\n");
        for r in d["rounds"].as_array().into_iter().flatten() {
            body.push_str(&format!("<details class=\"card round\"><summary>{}</summary>\n", round_title(d, r)));
            body.push_str(&format!("<p class=\"t3 small\">{} started west.</p>", side_label(d, r["west"].as_str().unwrap_or("A"))));
            let several = r["battles"].is_array();
            if several {
                let each: Vec<String> = r["battles"].as_array().into_iter().flatten().map(|b| {
                    let who = b["winner"].as_str().map_or("a draw".to_string(), |w| format!("{} won", side_label(d, w)));
                    format!("Battle {}: {}", i(&b["battle"]), ending_words(&who, b["how"].as_str().unwrap_or(""), i(&b["ticks"])))
                }).collect();
                body.push_str(&format!("<p class=\"t2 small\">{}</p><p class=\"t3 small\">The numbers below are added over the round's battles.</p>", each.join("<br>")));
            }
            body.push_str(&card_head(d));
            block(&r["A"], &r["B"], &r["shared"], several, &mut body);
            let b = &r["breaks_before"];
            if !b.is_null() && b.as_object().is_some_and(|o| !o.is_empty()) {
                body.push_str("<h3>The break before this round</h3>\n");
                let f = |s: &str| -> String {
                    let x = &b[s];
                    if x.is_null() {
                        "—".into()
                    } else if x["forced"] == true {
                        "the runner took the script away".into()
                    } else if x["hand_in_failed"] == true {
                        "kept, the hand-in failed".into()
                    } else if x["changed"] == true {
                        format!("changed · +{} −{} lines", i(&x["plus"]), i(&x["minus"]))
                    } else {
                        "kept".into()
                    }
                };
                body.push_str(&row2("script_change", f("A"), f("B")));
            }
            body.push_str("</details>\n");
        }
        body.push_str(&breaks_html(d));
    }
    body.push_str("<section class=\"card\"><h2>Not measured</h2>\n");
    for l in d["left_out"].as_array().into_iter().flatten() {
        body.push_str(&format!("<p><b>{}</b>: {}</p>\n", html_escape(l["what"].as_str().unwrap_or("")), html_escape(l["why"].as_str().unwrap_or(""))));
    }
    body.push_str("</section>\n<details class=\"card\" id=\"glossary\"><summary>Glossary: how each number is measured</summary>\n<dl>\n");
    for g in d["glossary"].as_array().into_iter().flatten() {
        body.push_str(&format!("<dt>{}</dt><dd>{}</dd>\n", html_escape(g["name"].as_str().unwrap_or("")), html_escape(g["text"].as_str().unwrap_or(""))));
    }
    body.push_str("</dl></details>\n");
    TEMPLATE
        .replace("{{CANARY}}", crate::record::CANARY)
        .replace("{{TITLE}}", &html_escape(&title))
        .replace("{{FONTS}}", &crate::viewer::fonts_css())
        .replace("{{CSS}}", CSS)
        .replace("{{BODY}}", &body)
}

// ---- files and the command -----------------------------------------------------------------------------------

/// The sheet's file names for a match id: (page, json).
pub fn file_names(d: &Value, dir: &Path) -> (String, String) {
    let page = crate::viewer::page_name(d, dir);
    let stem = page.strip_suffix(".html").unwrap_or(&page);
    (format!("{stem}-sheet.html"), format!("{stem}-sheet.json"))
}

/// The sheet's two files as text: (page, json). The replay page's file name is linked from the page when given.
pub fn render(dir: &Path, replay_link: Option<&str>) -> Result<(String, String, Value), String> {
    let d = sheet_data(dir)?;
    let page = sheet_page(&d, replay_link);
    let json = serde_json::to_string_pretty(&d).map_err(|e| e.to_string())? + "\n";
    Ok((page, json, d))
}

/// Writes the sheet of a finished match into `out`: the page (with OFL.txt beside it, and a link in the settings'
/// `view_links` folder when `out` is the views folder) and its JSON. Returns the two paths.
pub fn write(dir: &Path, out: &Path) -> Result<(PathBuf, PathBuf), String> {
    let d = sheet_data(dir)?;
    let (page_name, json_name) = file_names(&d, dir);
    let page = sheet_page(&d, Some(&crate::viewer::page_name(&d, dir)));
    let json = serde_json::to_string_pretty(&d).map_err(|e| e.to_string())? + "\n";
    let html = crate::viewer::write_page(out, &page_name, &page)?;
    let jpath = out.join(&json_name);
    std::fs::write(&jpath, json).map_err(|e| format!("{}: {e}", jpath.display()))?;
    Ok((html, jpath))
}

/// Writes the sheet into the match folder itself, beside result.json: `sheet.html` and `sheet.json`.
pub fn write_in_folder(dir: &Path) -> Result<(), String> {
    let (page, json, _) = render(dir, None)?;
    crate::hostfile::write_host_file(dir, "sheet.html", page)?;
    crate::hostfile::write_host_file(dir, "sheet.json", json)
}

const USAGE: &str = "battlebench sheet MATCH_DIR... [--out DIR]
    Writes the stat sheet of each finished match folder: <id>-sheet.html (a page for a phone) and <id>-sheet.json (the
    same numbers) to DIR (default: the settings' \"views\", else views/). The sheet is made of the match's records only:
    no model call, no clock, no randomness, and the same folder gives the same bytes. A match without result.json is
    not finished and has no sheet.";

/// `battlebench sheet MATCH_DIR... [--out DIR]`.
pub fn main(args: &[String]) -> Result<(), String> {
    let mut dirs = vec![];
    let mut out = None;
    let mut k = 0;
    while k < args.len() {
        match args[k].as_str() {
            "--out" => {
                out = Some(PathBuf::from(args.get(k + 1).ok_or(USAGE)?));
                k += 1;
            }
            "-h" | "--help" => return Err(USAGE.into()),
            a if a.starts_with("--") => return Err(format!("sheet: unknown option {a}\n{USAGE}")),
            a => dirs.push(PathBuf::from(a)),
        }
        k += 1;
    }
    if dirs.is_empty() {
        return Err(USAGE.into());
    }
    let out = crate::viewer::out_dir(out)?;
    for dir in dirs {
        host_dir(&dir, "").map_err(|e| format!("{}: {e}", dir.display()))?;
        let (html, json) = write(&dir, &out).map_err(|e| format!("{}: {e}", dir.display()))?;
        println!("{}\n{}", html.display(), json.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_its_first_two_lines_with_something_in_them() {
        assert_eq!(first_two_lines("# Round 1\n\nlost 0-30\nmore\n"), ["# Round 1", "lost 0-30"]);
        assert_eq!(first_two_lines("one\r\ntwo\r\nthree"), ["one", "two"]);
        assert_eq!(first_two_lines("only"), ["only"]);
        assert!(first_two_lines("\n  \n").is_empty());
        let long = "x".repeat(700);
        assert_eq!(first_two_lines(&long)[0].chars().count(), NOTE_LINE_MAX + 1);
    }

    #[test]
    fn ops_have_a_unit_and_one_decimal() {
        assert_eq!(ops_text(&json!(812)), "812 ops");
        assert_eq!(ops_text(&json!(26017.0)), "26.0 k ops");
        assert_eq!(ops_text(&json!(30704056.5)), "30.7 M ops");
        assert_eq!(ops_text(&json!(78639926)), "78.6 M ops");
        assert_eq!(ops_text(&json!(41887841.0)), "41.9 M ops");
        assert_eq!(ops_text(&Value::Null), "—");
    }

    #[test]
    fn an_ending_is_said_in_plain_words() {
        assert_eq!(ending_words("Opus 5.5 won", "time", 1800), "Opus 5.5 won on armour at the time limit (1:30.0)");
        assert_eq!(ending_words("Fable 5.2 won", "destroyed", 1113), "Fable 5.2 won by destroying the enemy (0:55.6)");
        assert_eq!(ending_words("a draw", "both-destroyed", 1113), "a draw, both tanks destroyed (0:55.6)");
        assert_eq!(ending_words("a draw", "time", 1800), "a draw on armour at the time limit (1:30.0)");
    }

    #[test]
    fn percentages_round_half_up_with_whole_numbers() {
        assert_eq!(pct(1, 3), Some(33.3));
        assert_eq!(pct(2, 3), Some(66.7));
        assert_eq!(pct(41, 42), Some(97.6));
        assert_eq!(pct(0, 0), None);
    }
}
