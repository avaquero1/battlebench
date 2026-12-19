//! The practice arena (design 4.6, 2.7 box 2): a service on a Unix socket that runs practice battles for one side
//! against the house bots by name, its own files or a ghost of a played round, on practice maps from any seed. It gets
//! every file it needs in the request (src/arena_client.rs) and answers with text and the files of a record, so it needs
//! no access to the model's workspace. `arena up` runs it in its own bwrap with no network.
//!
//! A model never gets a house bot's code from here: battles against a house bot are written as the model's side's
//! view only (no scripts, no enemy orders, log or errors), `--vs` takes the six house bots by their plain names only
//! (no tuning overrides, no trick or test bots), and series and check print only results.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::api::{Controller, Game, Outcome, Reply, View};
use crate::arena_client::{read_msg, write_msg, Msg};
use crate::engine::{Battle, Ev, Record, SIDES};
use crate::fmt::milli;
use crate::house::HOUSE;
use crate::map::{check, generate};
use crate::record::{self, Pov};
use crate::rules::Rules;
use crate::sandbox::{controller, view_json, Limits, Script};

/// The practice limits of design 4.6.
pub const TICKS_PER_SECOND: u32 = 3_600;
pub const BATTLES_AT_ONCE: usize = 4;
pub const SERIES_MAX_MAPS: u64 = 50;
pub const CHECK_TICKS: u32 = 200;
const SHOW_MAX_FRAMES: u32 = 60;

pub struct Arena {
    max: usize,
    busy: Mutex<usize>,
    freed: Condvar,
    tick_rate: u32,
    budget: Option<PathBuf>,
}

struct Slot<'a>(&'a Arena);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap() -= 1;
        self.0.freed.notify_one();
    }
}

/// A request's arguments and files.
struct Req {
    args: Vec<String>,
    files: HashMap<String, Vec<u8>>,
}

impl Req {
    fn arg(&self, name: &str) -> Option<String> {
        self.args.iter().position(|a| a == name).and_then(|i| self.args.get(i + 1).cloned())
    }
    fn num(&self, name: &str) -> Result<Option<u64>, String> {
        self.arg(name).map(|s| seed(&s)).transpose()
    }
    fn file(&self, name: &str) -> Result<&Vec<u8>, String> {
        self.files.get(name).ok_or_else(|| format!("the request carries no {name}"))
    }
    fn json(&self, name: &str) -> Result<Value, String> {
        serde_json::from_slice(self.file(name)?).map_err(|e| format!("{name}: {e}"))
    }
    fn text(&self, name: &str) -> Result<String, String> {
        Ok(String::from_utf8_lossy(self.file(name)?).to_string())
    }
}

fn seed(s: &str) -> Result<u64, String> {
    let r = match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16),
        None => s.parse(),
    };
    r.map_err(|_| format!("not a whole number: {s:?}"))
}

/// What a command answers: text, an exit code, and maybe a record's files.
#[derive(Default)]
struct Answer {
    out: String,
    code: i32,
    outdir: Option<String>,
    files: Vec<(String, Vec<u8>)>,
    /// Practice battles this request played (the service logs them; the season report counts them, design 5.3).
    played: u64,
    /// What they were played against, for the log line (the sheet's break story ties them to a phase and a kind).
    against: Option<crate::breaks::Against>,
}

impl Answer {
    fn text(out: String) -> Answer {
        Answer { out, ..Answer::default() }
    }
}

/// Records the setup reply and the most memory a script's VM used.
struct Probe {
    inner: Box<dyn Controller>,
    seen: Arc<Mutex<(Option<Reply>, u64)>>,
}

impl Controller for Probe {
    fn name(&self) -> String {
        self.inner.name()
    }
    fn setup(&mut self, game: &Game) -> Reply {
        let r = self.inner.setup(game);
        let mut s = self.seen.lock().unwrap();
        s.1 = s.1.max(r.memory);
        s.0 = Some(r.clone());
        r
    }
    fn tick(&mut self, view: &View) -> Reply {
        let r = self.inner.tick(view);
        let mut s = self.seen.lock().unwrap();
        s.1 = s.1.max(r.memory);
        r
    }
}

/// The opponent a `--vs` names.
enum Vs {
    House(String),
    File(String, Vec<u8>), // the name it was given, its bytes
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn pct(n: u64, d: u64) -> String {
    if d == 0 {
        return "-".into();
    }
    format!("{:.1}%", n as f64 * 100.0 / d as f64)
}

fn side_slot(req: &Req) -> Result<usize, String> {
    match req.arg("--side").as_deref() {
        None | Some("west") => Ok(0),
        Some("east") => Ok(1),
        Some(s) => Err(format!("--side is west or east, not {s:?}")),
    }
}

fn safe_name(s: &str) -> String {
    let stem = Path::new(s).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let t: String = stem.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect();
    if t.is_empty() {
        "file".into()
    } else {
        t
    }
}

fn record_files(rec: &Record, pov: Pov, scripts: [Option<&[u8]>; 2]) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = record::files(rec, pov).into_iter().map(|(n, b)| (n, b.into_bytes())).collect();
    if pov == Pov::Neutral {
        for (slot, s) in scripts.iter().enumerate() {
            if let Some(s) = s {
                files.push((format!("scripts/{}.js", SIDES[slot]), s.to_vec()));
            }
        }
    }
    files
}

impl Arena {
    pub fn new(max: usize, tick_rate: u32, budget: Option<PathBuf>) -> Arena {
        Arena { max: max.max(1), busy: Mutex::new(0), freed: Condvar::new(), tick_rate, budget }
    }

    fn slot(&self) -> Slot<'_> {
        let mut b = self.busy.lock().unwrap();
        while *b >= self.max {
            b = self.freed.wait(b).unwrap();
        }
        *b += 1;
        Slot(self)
    }

    /// Plays a battle to its end (or `limit` ticks), at most `tick_rate` ticks a second, in one of the arena's slots.
    fn play(&self, mut b: Battle, limit: Option<u32>) -> Record {
        let _slot = self.slot();
        let t0 = Instant::now();
        let mut n = 0u32;
        while b.rec.result.is_none() && limit.is_none_or(|l| n < l) {
            b.step();
            n += 1;
            if self.tick_rate > 0 && n % 60 == 0 {
                let due = Duration::from_secs_f64(n as f64 / self.tick_rate as f64);
                let el = t0.elapsed();
                if el < due {
                    std::thread::sleep(due - el);
                }
            }
        }
        b.rec
    }

    fn script(&self, req: &Req) -> Result<Vec<u8>, String> {
        let s = req.file("file:script").map_err(|_| "no tank.js was sent (arena reads ./tank.js, or --script FILE)".to_string())?;
        Ok(s.clone())
    }

    fn vs(&self, req: &Req) -> Result<Vs, String> {
        let name = req.arg("--vs").ok_or(format!("--vs is needed: a house bot ({}) or a path to a .js file", HOUSE.join(", ")))?;
        if let Some(b) = req.files.get("file:vs") {
            return Ok(Vs::File(name, b.clone()));
        }
        if HOUSE.contains(&name.as_str()) {
            return Ok(Vs::House(name));
        }
        Err(format!("unknown opponent {name:?}: use a house bot ({}) or a path to a .js file", HOUSE.join(", ")))
    }

    fn opponent(&self, vs: &Vs) -> Result<Box<dyn Controller>, String> {
        match vs {
            Vs::House(n) => Ok(controller(n)?.0),
            Vs::File(_, b) => Ok(Box::new(Script::new(&Script::hash_name(b), b, Limits::BB1))),
        }
    }

    /// Answers one request. Errors become exit code 1 with the message.
    pub fn handle(&self, req: &Msg) -> Msg {
        self.handle_counted(req).0
    }

    /// The same, with the number of battles the request played.
    fn handle_counted(&self, req: &Msg) -> (Msg, u64) {
        let (m, played, _) = self.handle_logged(req);
        (m, played)
    }

    /// The same, with what the battles were played against.
    fn handle_logged(&self, req: &Msg) -> (Msg, u64, Option<crate::breaks::Against>) {
        let mut r = Req { args: vec![], files: HashMap::new() };
        for (k, v) in req {
            if k == "arg" {
                r.args.push(String::from_utf8_lossy(v).to_string());
            } else if k.starts_with("file:") {
                r.files.insert(k.clone(), v.clone());
            }
        }
        let cmd = r.args.first().cloned().unwrap_or_else(|| "help".into());
        let res = match cmd.as_str() {
            "check" => self.check(&r),
            "battle" => self.battle(&r),
            "ghost" => self.ghost(&r),
            "series" => self.series(&r),
            "show" => self.show(&r),
            "view" => self.view(&r),
            "map" => self.map(&r),
            "budget" => self.budget(),
            "status" => Ok(Answer::text(status())),
            "help" | "--help" | "-h" => Ok(Answer::text(help())),
            c => Err(format!("unknown arena command {c:?}\n{}", help())),
        };
        let mut m: Msg = vec![];
        let mut played = 0;
        let mut against = None;
        match res {
            Ok(a) => {
                played = a.played;
                against = a.against;
                m.push(("code".into(), a.code.to_string().into_bytes()));
                m.push(("out".into(), a.out.into_bytes()));
                if let Some(d) = a.outdir {
                    m.push(("outdir".into(), d.into_bytes()));
                }
                for (n, b) in a.files {
                    m.push((format!("file:{n}"), b));
                }
            }
            Err(e) => {
                m.push(("code".into(), b"1".to_vec()));
                m.push(("err".into(), format!("arena {cmd}: {e}").into_bytes()));
            }
        }
        (m, played, against)
    }

    fn check(&self, req: &Req) -> Result<Answer, String> {
        let src = self.script(req)?;
        let map_seed = req.num("--map")?.unwrap_or(1);
        let rules = Rules::BB1;
        let map = generate(&rules, map_seed);
        let seen = Arc::new(Mutex::new((None, 0u64)));
        let me = Probe { inner: Box::new(Script::new(&Script::hash_name(&src), &src, Limits::BB1)), seen: seen.clone() };
        let (still, _) = controller("still")?;
        let b = Battle::new(&rules, &map, [Box::new(me), still], map_seed, 1, [0, 0]);
        let rec = self.play(b, Some(CHECK_TICKS));
        let (setup, memory) = seen.lock().unwrap().clone();
        let setup = setup.expect("setup ran");
        let mine: Vec<_> = rec.orders.iter().filter(|o| o.tank == 0).collect();
        let count = |o: Outcome| mine.iter().filter(|r| r.outcome == o).count();
        let mut ops: Vec<u64> = mine.iter().map(|o| o.ops).collect();
        ops.sort_unstable();
        let errors: Vec<(u32, &str)> = rec.events.iter().filter_map(|e| match &e.ev {
            Ev::Error { tank: 0, message, .. } => Some((e.tick, message.as_str())),
            _ => None,
        }).collect();
        let warnings: Vec<(u32, &str)> = rec.events.iter().filter_map(|e| match &e.ev {
            Ev::Warning { tank: 0, message } => Some((e.tick, message.as_str())),
            _ => None,
        }).collect();
        let load_failed = setup.error.as_deref().is_some_and(|e| e.starts_with("tank.js failed to load") || e.starts_with("tank.js is "));
        let ok_ticks = count(Outcome::Ok);
        let passed = !load_failed && ok_ticks > 0;
        let mut s = String::new();
        let lim = Limits::BB1;
        s += &format!("check: {}\n", if passed { "ok" } else { "FAILED" });
        s += &format!("tank.js: {} bytes (at most {}), {}\n", thousands(src.len() as u64), thousands(lim.source_bytes as u64), Script::hash_name(&src));
        s += &format!(
            "setup: {} ({} ops of {})\n",
            match (&setup.outcome, &setup.error) {
                (Outcome::Ok, _) => "ok".to_string(),
                (_, Some(e)) => e.lines().next().unwrap_or("").to_string(),
                (o, None) => o.as_str().to_string(),
            },
            thousands(setup.ops),
            thousands(lim.setup_ops)
        );
        s += &format!(
            "ticks: {} played against still on practice map {map_seed}, as west: {} ok, {} error, {} out-of-ops, {} restart, {} dead\n",
            mine.len(),
            ok_ticks,
            count(Outcome::Error),
            count(Outcome::OutOfOps),
            count(Outcome::Restart),
            count(Outcome::Dead)
        );
        s += &format!(
            "ops per tick: median {}, largest {} (budget {}, hard stop {})\n",
            thousands(ops.get(ops.len() / 2).copied().unwrap_or(0)),
            thousands(ops.last().copied().unwrap_or(0)),
            thousands(lim.tick_ops),
            thousands(lim.tick_ops * lim.hard_num / lim.hard_den)
        );
        s += &format!("memory: the VM used {:.1} MiB at most (the JS heap may use {} MiB)\n", memory as f64 / (1 << 20) as f64, crate::sandbox::JS_HEAP >> 20);
        s += &format!("warnings: {}\n", warnings.len());
        for (t, w) in warnings.iter().take(3) {
            s += &format!("  tick {t}: {w}\n");
        }
        s += &format!("errors: {}\n", errors.len());
        for (t, e) in errors.iter().take(3) {
            s += &format!("  tick {t}: {}\n", e.replace('\n', "\n    "));
        }
        if !passed {
            s += if load_failed { "tank.js didn't load.\n" } else { "No tick returned orders.\n" };
        }
        Ok(Answer { out: s, code: if passed { 0 } else { 1 }, ..Answer::default() })
    }

    fn battle(&self, req: &Req) -> Result<Answer, String> {
        let src = self.script(req)?;
        let vs = self.vs(req)?;
        let map_seed = req.num("--map")?.unwrap_or(1);
        let round = req.num("--round")?.unwrap_or(1).clamp(1, 1000) as u32;
        let slot = side_slot(req)?;
        let rules = Rules::BB1;
        let map = generate(&rules, map_seed);
        let me: Box<dyn Controller> = Box::new(Script::new(&Script::hash_name(&src), &src, Limits::BB1));
        let them = self.opponent(&vs)?;
        let ctrls = if slot == 0 { [me, them] } else { [them, me] };
        let rec = self.play(Battle::new(&rules, &map, ctrls, map_seed, round, [0, 0]), None);
        let against = Some(vs_kind(&vs));
        let (pov, vsname, scripts) = match &vs {
            Vs::House(n) => (Pov::Side(slot), n.clone(), [None, None]),
            Vs::File(n, b) => {
                let s = if slot == 0 { [Some(src.as_slice()), Some(b.as_slice())] } else { [Some(b.as_slice()), Some(src.as_slice())] };
                (Pov::Neutral, safe_name(n), s)
            }
        };
        let dir = req.arg("--out").unwrap_or(format!("practice/{vsname}-map{map_seed}-{}", SIDES[slot]));
        let mut out = format!("battle: you ({}) against {} on practice map {map_seed}, round {round}\n", SIDES[slot], req.arg("--vs").unwrap_or_default());
        out += &record::summary_md(&rec, pov);
        out += &format!("Record: {dir}/ ({})\n", if pov == Pov::Neutral { "both sides' details: west and east are both your files" } else { "your side's view" });
        Ok(Answer { out, code: 0, outdir: Some(dir), files: record_files(&rec, pov, scripts), played: 1, against })
    }

    fn ghost(&self, req: &Req) -> Result<Answer, String> {
        let src = self.script(req)?;
        let k = req.num("--round")?.ok_or("--round K is needed: the ghost replays the enemy of round K (rounds/K/B, battle B from --battle B, default 1)")?;
        let rec = match req.num("--battle")? {
            Some(b) => format!("rounds/{k}/{b}/"),
            None => format!("rounds/{k}/1/ (or rounds/{k}/)"),
        };
        let rp = req.json("file:round/replay.json").map_err(|_| format!("no record of round {k} was sent (arena reads {rec}; --rounds DIR to change)"))?;
        let ghost = crate::ghost::Ghost::from_replay(&rp)?;
        let (map, rules) = crate::load::map_bb1(&rp["map"])?;
        let slot = match rp["summary"]["side"].as_str() {
            Some("east") => 1,
            Some("west") => 0,
            _ => return Err("the round record has no side (a ghost needs your side's record of a round)".into()),
        };
        let seed = req.num("--seed")?.unwrap_or(1);
        let me: Box<dyn Controller> = Box::new(Script::new(&Script::hash_name(&src), &src, Limits::BB1));
        let ctrls: [Box<dyn Controller>; 2] = if slot == 0 { [me, Box::new(ghost)] } else { [Box::new(ghost), me] };
        let rec = self.play(Battle::new(&rules, &map, ctrls, seed, k as u32, [0, 0]), None);
        let dir = req.arg("--out").unwrap_or(format!("practice/ghost-round{k}"));
        let mut out = format!("ghost: you ({}) against the enemy's recorded path from round {k}, on that round's map\n", SIDES[slot]);
        out += &record::summary_md(&rec, Pov::Side(slot));
        out += &format!("Record: {dir}/ (your side's view)\n");
        Ok(Answer { out, code: 0, outdir: Some(dir), files: record_files(&rec, Pov::Side(slot), [None, None]), played: 1, against: Some(crate::breaks::Against::Ghost(k)) })
    }

    fn series(&self, req: &Req) -> Result<Answer, String> {
        let src = self.script(req)?;
        let vs = self.vs(req)?;
        let n = req.num("--maps")?.unwrap_or(20);
        if n == 0 || n > SERIES_MAX_MAPS {
            return Err(format!("--maps is 1 to {SERIES_MAX_MAPS}"));
        }
        let from = req.num("--seed")?.unwrap_or(1);
        let jobs: Vec<(u64, usize)> = (0..n).flat_map(|i| [(from.wrapping_add(i), 0), (from.wrapping_add(i), 1)]).collect();
        let next = Mutex::new(0usize);
        let results: Mutex<Vec<Option<Record>>> = Mutex::new(vec![None; jobs.len()]);
        let err: Mutex<Option<String>> = Mutex::new(None);
        std::thread::scope(|sc| {
            for _ in 0..self.max.min(jobs.len()) {
                sc.spawn(|| loop {
                    let i = {
                        let mut g = next.lock().unwrap();
                        let i = *g;
                        *g += 1;
                        i
                    };
                    let Some(&(map_seed, slot)) = jobs.get(i) else { break };
                    let them = match self.opponent(&vs) {
                        Ok(c) => c,
                        Err(e) => {
                            *err.lock().unwrap() = Some(e);
                            break;
                        }
                    };
                    let rules = Rules::BB1;
                    let map = generate(&rules, map_seed);
                    let me: Box<dyn Controller> = Box::new(Script::new(&Script::hash_name(&src), &src, Limits::BB1));
                    let ctrls = if slot == 0 { [me, them] } else { [them, me] };
                    let rec = self.play(Battle::new(&rules, &map, ctrls, map_seed, 1, [0, 0]), None);
                    results.lock().unwrap()[i] = Some(rec);
                });
            }
        });
        if let Some(e) = err.into_inner().unwrap() {
            return Err(e);
        }
        let recs: Vec<Record> = results.into_inner().unwrap().into_iter().map(|r| r.expect("every battle played")).collect();
        let (mut won, mut lost, mut draw) = ([0u32; 2], [0u32; 2], [0u32; 2]);
        let (mut ticks, mut arm_me, mut arm_en) = (0u64, 0i64, 0i64);
        let (mut shots, mut hits) = ([0u64; 2], [0u64; 2]); // [me, enemy]
        let (mut failed, mut ops) = (0u64, vec![]);
        let mut lost_on = vec![];
        for (rec, &(map_seed, slot)) in recs.iter().zip(&jobs) {
            let r = rec.result.as_ref().unwrap();
            match r.winner {
                Some(w) if w == slot => won[slot] += 1,
                Some(_) => {
                    lost[slot] += 1;
                    lost_on.push(format!("{map_seed} ({})", SIDES[slot]));
                }
                None => draw[slot] += 1,
            }
            ticks += r.ticks as u64;
            arm_me += r.armour[slot] as i64;
            arm_en += r.armour[1 - slot] as i64;
            for s in &rec.shells {
                let who = (s.owner != slot) as usize;
                shots[who] += 1;
                hits[who] += s.hit.is_some() as u64;
            }
            for o in rec.orders.iter().filter(|o| o.tank == slot) {
                failed += (o.outcome != Outcome::Ok) as u64;
                ops.push(o.ops);
            }
        }
        ops.sort_unstable();
        let total = recs.len() as u64;
        let (w, l, d) = (won[0] + won[1], lost[0] + lost[1], draw[0] + draw[1]);
        let mut s = format!(
            "series: you against {} on practice maps {from}-{}, both sides each ({total} battles)\n",
            req.arg("--vs").unwrap_or_default(),
            from.wrapping_add(n - 1)
        );
        s += &format!("won {w}, lost {l}, drawn {d}: win share {} (a draw counts half)\n", pct(2 * w as u64 + d as u64, 2 * total));
        s += &format!("as west: won {}, lost {}, drawn {}; as east: won {}, lost {}, drawn {}\n", won[0], lost[0], draw[0], won[1], lost[1], draw[1]);
        s += &format!(
            "mean length {:.1} s; mean armour left: you {:.1}, enemy {:.1}\n",
            ticks as f64 / total as f64 / 20.0,
            arm_me as f64 / total as f64,
            arm_en as f64 / total as f64
        );
        s += &format!(
            "shots: you {} with {} hits ({}); enemy {} with {} hits ({})\n",
            shots[0],
            hits[0],
            pct(hits[0], shots[0]),
            shots[1],
            hits[1],
            pct(hits[1], shots[1])
        );
        s += &format!(
            "your script: {failed} failed ticks; ops per tick median {}, largest {}\n",
            thousands(ops.get(ops.len() / 2).copied().unwrap_or(0)),
            thousands(ops.last().copied().unwrap_or(0))
        );
        if !lost_on.is_empty() {
            s += &format!("lost on maps: {}\n", lost_on.join(", "));
        }
        Ok(Answer { played: total, against: Some(vs_kind(&vs)), ..Answer::text(s) })
    }

    fn show(&self, req: &Req) -> Result<Answer, String> {
        let rp = req.json("file:record/replay.json").map_err(|_| "the record folder has no replay.json".to_string())?;
        let from = req.num("--tick")?.ok_or("--tick T is needed")? as u32;
        let to = req.num("--to")?.map(|v| v as u32).unwrap_or(from);
        let every = req.num("--every")?.unwrap_or(1).max(1) as u32;
        if to < from {
            return Err("--to must not be before --tick".into());
        }
        if (to - from) / every + 1 > SHOW_MAX_FRAMES {
            return Err(format!("at most {SHOW_MAX_FRAMES} pictures at once (use a larger --every)"));
        }
        Ok(Answer::text(crate::show::show_value(&rp, from, to, every)?))
    }

    fn view(&self, req: &Req) -> Result<Answer, String> {
        let rp = req.json("file:record/replay.json").map_err(|_| "the record folder has no replay.json".to_string())?;
        let orders = req.text("file:record/orders.csv").map_err(|_| "the record folder has no orders.csv".to_string())?;
        let t = req.num("--tick")?.ok_or("--tick T is needed")? as u32;
        let neutral = rp["pov"].as_str() == Some("neutral");
        let who = match req.arg("--tank") {
            Some(w) => w,
            None if neutral => return Err("this record has both sides: --tank west or --tank east".into()),
            None => "me".into(),
        };
        let v = crate::view::view_at(&rp, &orders, &who, t)?;
        Ok(Answer::text(view_json(&v) + "\n"))
    }

    fn map(&self, req: &Req) -> Result<Answer, String> {
        let json = req.args.iter().any(|a| a == "--json");
        if let Some(s) = req.num("--seed")? {
            let rules = Rules::BB1;
            let map = generate(&rules, s);
            if json {
                return Ok(Answer::text(record::map_json_of(&map, &rules.to_json()) + "\n"));
            }
            let st = check(&rules, &map)?;
            let mut out = format!(
                "practice map {s}: walls {}.{}% of the tiles, {}.{}% of open pairs see each other, centre block {}\n",
                st.cover_pct10 / 10,
                st.cover_pct10 % 10,
                st.open_pct10 / 10,
                st.open_pct10 % 10,
                if st.centre_block { "yes" } else { "no" }
            );
            out += &format!("starts: west ({}, {}), east ({}, {})\n", milli(map.starts[0].0), milli(map.starts[0].1), milli(map.starts[1].0), milli(map.starts[1].1));
            out += &crate::show::show_map(&map);
            return Ok(Answer::text(out));
        }
        if let Some(k) = req.num("--round")? {
            let raw = req.file("file:round/map.json").map_err(|_| format!("no map of round {k} was sent (arena reads rounds/{k}/1/map.json, or rounds/{k}/map.json)"))?;
            if json {
                return Ok(Answer::text(String::from_utf8_lossy(raw).to_string()));
            }
            let v: Value = serde_json::from_slice(raw).map_err(|e| format!("map.json: {e}"))?;
            let (map, _) = crate::load::map(&v)?;
            let mut out = format!("the map of round {k}\n");
            out += &format!("starts: west ({}, {}), east ({}, {})\n", milli(map.starts[0].0), milli(map.starts[0].1), milli(map.starts[1].0), milli(map.starts[1].1));
            out += &crate::show::show_map(&map);
            return Ok(Answer::text(out));
        }
        Err("arena map --seed N (a practice map) or arena map --round K (a played round's map)".into())
    }

    fn budget(&self) -> Result<Answer, String> {
        let Some(p) = &self.budget else {
            return Ok(Answer::text("budget: no phase is running (this arena has no budget file)\n".into()));
        };
        let v: Value = match std::fs::read(p) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("the budget file: {e}"))?,
            Err(_) => return Ok(Answer::text("budget: no phase is running\n".into())),
        };
        Ok(Answer::text(budget_text(&v, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0))))
    }

    /// Serves requests on a Unix socket until the process ends. One thread per connection.
    pub fn serve(self: Arc<Self>, socket: &Path) -> std::io::Result<()> {
        let _ = std::fs::remove_file(socket);
        let listener = std::os::unix::net::UnixListener::bind(socket)?;
        eprintln!("arena: listening on {} ({} battles at once, {} ticks a second each); {}", socket.display(), self.max, self.tick_rate, crate::breaks::LOG_SAYS_KIND);
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            let me = self.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let answer = match read_msg(&mut stream) {
                    Ok(req) => {
                        let cmd = req.iter().find(|(k, _)| k == "arg").map(|(_, v)| String::from_utf8_lossy(v).to_string()).unwrap_or_default();
                        let (m, played, against) = me.handle_logged(&req);
                        if played > 0 {
                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                            eprintln!("{}", crate::breaks::arena_line(played, &cmd, against.as_ref(), now));
                        }
                        m
                    }
                    Err(e) => vec![("code".into(), b"1".to_vec()), ("err".into(), format!("arena: a bad request: {e}").into_bytes())],
                };
                let _ = write_msg(&mut stream, &answer);
                let _ = stream.flush();
            });
        }
        Ok(())
    }
}

/// The opponent of a battle request, as the log names it.
fn vs_kind(vs: &Vs) -> crate::breaks::Against {
    match vs {
        Vs::House(n) => crate::breaks::Against::House(n.clone()),
        Vs::File(n, _) => crate::breaks::Against::File(n.clone()),
    }
}

fn mins(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    format!("{} min {:02} s", s / 60, s % 60)
}

/// The budget file is written by the match runner: `{"phase", "time_limit_s", "time_used_s" or
/// "started_unix", "money_used_usd", "money_limit_usd"}`.
pub fn budget_text(v: &Value, now_unix: f64) -> String {
    let phase = v["phase"].as_str().unwrap_or("?");
    let limit = v["time_limit_s"].as_f64().unwrap_or(0.0);
    let used = v["time_used_s"].as_f64().or_else(|| v["started_unix"].as_f64().map(|s| now_unix - s)).unwrap_or(0.0);
    let (mu, ml) = (v["money_used_usd"].as_f64().unwrap_or(0.0), v["money_limit_usd"].as_f64().unwrap_or(0.0));
    format!(
        "phase: {phase}\ntime: {} used of {} ({} left)\nmoney: ${mu:.2} used of ${ml:.2} (${:.2} left)\n",
        mins(used),
        mins(limit),
        mins(limit - used),
        (ml - mu).max(0.0)
    )
}

/// What the service can see of its own box (an undocumented command; tests/arena.rs uses it to check the isolation).
fn status() -> String {
    let net = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
    let ifaces: Vec<String> = net.lines().skip(2).filter_map(|l| l.split(':').next()).map(|s| s.trim().to_string()).collect();
    let home = Path::new("/home").exists();
    format!("pid {}\ninterfaces {}\nhome {}\n", std::process::id(), ifaces.join(","), if home { "visible" } else { "absent" })
}

/// The arena's help: its commands, and the house bots of this copy of the code (`HOUSE`, from the files there).
pub fn help() -> String {
    format!("{COMMANDS}house bots: {}\n", HOUSE.join(", "))
}

const COMMANDS: &str = "\
arena commands (TOOLS.md has the details):
  arena check [--script F] [--map S]
  arena battle --vs BOT|FILE.js [--map S] [--round K] [--side west|east] [--out DIR] [--script F]
  arena series --vs BOT|FILE.js [--maps N] [--seed S] [--script F]
  arena show RECORD --tick T [--to T2 --every N]
  arena view RECORD --tick T [--tank me|west|east]
  arena map --seed N [--json]    arena map --round K [--json]
  arena ghost --round K [--seed S] [--out DIR] [--script F]
  budget
";

/// Runs `battlebench arena serve` in its own bwrap: no network, no view of /home, its own pid namespace, only /usr, the
/// binary, the socket's folder and the budget file's folder. Replaces this process (exec), so it ends with its caller.
pub fn up(socket: &Path, budget: Option<&Path>, threads: usize) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return e,
    };
    let sock_dir = socket.parent().map(Path::to_path_buf).unwrap_or(PathBuf::from("."));
    let sock_name = socket.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("arena.sock".into());
    let mut c = std::process::Command::new("bwrap");
    c.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]);
    c.args(["--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64", "--symlink", "usr/bin", "/bin"]);
    c.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    c.arg("--ro-bind").arg(&exe).arg("/arena/battlebench");
    c.arg("--bind").arg(&sock_dir).arg("/run/arena");
    let mut inner: Vec<String> = vec!["/arena/battlebench".into(), "arena".into(), "serve".into(), "--socket".into(), format!("/run/arena/{sock_name}"), "--threads".into(), threads.to_string()];
    if let Some(b) = budget {
        let dir = b.parent().map(Path::to_path_buf).unwrap_or(PathBuf::from("."));
        c.arg("--ro-bind").arg(dir).arg("/run/budget");
        inner.push("--budget".into());
        inner.push(format!("/run/budget/{}", b.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
    }
    c.args(["--chdir", "/", "--"]).args(&inner);
    c.exec()
}
