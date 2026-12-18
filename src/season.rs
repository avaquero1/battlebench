//! `battlebench season`: the season page (design 5.4, 5.7 and 5.8): the matches, the table, the chart of rating against
//! dollars per side, and the diagnostics beside the rating. Plain HTML and SVG, no script.
//!
//! The ratings and the gauntlet's scores (Build, General, each version's) come from a ratings file, `{"format":
//! "bb1-ratings/1", "made_up": bool, "cells": {"<cell>": {"rating", "lo", "hi", "build", "general",
//! "gauntlet_versions"}}}`, which the ladder writes. Everything else is counted here from the match folders
//! (Grounded, Running and Size by `diag`).

use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::harness::Harness;
use crate::hostfile::{read_host_json, read_host_text, READ_MAX};
use crate::load::read_json;
use crate::viewer::{html_escape, side_names};

const CSS: &str = include_str!("../viewer/season.css");

/// One cell (design 5.2: a lane's model at one effort, or a house bot) over every match it played.
#[derive(Default)]
pub struct Cell {
    pub name: String,
    pub effort: Option<String>,
    /// The harness the cell plays in ("Claude Code"; "Battle Bench harness 1"), the versions its matches recorded, and the
    /// lanes (login routes) it was played through.
    pub harness: String,
    pub harness_versions: std::collections::BTreeSet<String>,
    pub lanes: std::collections::BTreeSet<String>,
    /// The cell's keys before the harness was part of them (one a lane), for a ratings file written then.
    pub legacy_keys: std::collections::BTreeSet<String>,
    pub house: bool,
    pub played: u32,
    pub completed: u32,
    pub failures: Vec<String>,
    pub matches: [u32; 3], // won, lost, drawn (rated matches only)
    pub rounds: [u32; 3],
    /// Dollars at list price of each completed side, and of each build and break of the completed sides (design 5.3,
    /// 5.5: failed sides are left out of the means and listed).
    pub usd: Vec<f64>,
    /// Dollars at list price of every model side of the cell, whatever its end (refused, void and the rest too): the
    /// real charge counts what was spent, not what was finished.
    pub spent: f64,
    /// The part of `spent` that went through an API-key lane (the API credit).
    pub spent_api: f64,
    pub build_usd: Vec<f64>,
    pub break_usd: Vec<f64>,
    /// Wall time of each build and break, and the time paused (the deal's pauses) and held (our caps), of the
    /// completed sides.
    pub build_s: Vec<f64>,
    pub break_s: Vec<f64>,
    pub paused_s: f64,
    pub held_s: f64,
    /// Practice battles the completed sides ran (from their arenas' logs); `practice_floor` is set when only the records kept in
    /// `work/practice` could be counted (an arena from before the log said so: a lower bound).
    pub practice: u32,
    pub practice_floor: bool,
    pub first: [f64; 2], // round 1: wins (draws half), rounds
    pub later: [f64; 2], // rounds 2-5
    pub bounce: [f64; 2], // the round after a lost round
    pub limits: BTreeMap<String, u32>,
    /// Every flag of every side: (match id, flag).
    pub flags: Vec<(String, String)>,
    /// Errors, soft stops, restarts and ops a tick over every battle played, and the rounds they make (design 5.7's Running).
    pub running: crate::diag::Running,
    /// Each model side's Grounded and Size (design 5.7).
    pub sides: Vec<crate::diag::Side>,
    /// Every script version each model side played, in order (a version that played rounds in a row is one), for the
    /// gauntlet: Build is the first's score, General the last's minus the first's.
    pub scripts: Vec<Vec<PathBuf>>,
}

impl Cell {
    pub fn mean(v: &[f64]) -> Option<f64> {
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    }

    /// What the diagnostics left out, for a note beside them: "1 of 3 sides left out (refused)". None when all completed.
    pub fn left_out_text(&self) -> Option<String> {
        (!self.failures.is_empty()).then(|| format!("{} of {} sides left out ({})", self.failures.len(), self.played, self.failures.join(", ")))
    }

    /// The display name with the sides the diagnostics left out, for the Markdown tables.
    pub fn name_with_left_out(&self) -> String {
        match self.left_out_text() {
            Some(t) => format!("{} ({t})", self.display_name()),
            None => self.display_name(),
        }
    }

    /// Mean dollars per completed side at list price.
    pub fn usd_per_side(&self) -> Option<f64> {
        Cell::mean(&self.usd)
    }

    /// Round win rate in rounds 2-5 minus round 1, in points.
    pub fn adapt(&self) -> Option<f64> {
        (self.first[1] > 0.0 && self.later[1] > 0.0).then(|| 100.0 * (self.later[0] / self.later[1] - self.first[0] / self.first[1]))
    }

    pub fn bounce_back(&self) -> Option<f64> {
        (self.bounce[1] > 0.0).then(|| self.bounce[0] / self.bounce[1])
    }

    /// The real charge (design 5.3): API credit, a plan, or nothing (a test lane, a house bot). A cell played through
    /// two lanes (the same harness on the API key and on a plan) names both.
    pub fn charge(&self) -> String {
        if self.house {
            return "—".into();
        }
        let mut parts: Vec<String> = vec![];
        if self.lanes.iter().any(|l| l.starts_with("api-key/")) {
            parts.push(format!("API credit {}", money(self.spent_api)));
        }
        if self.lanes.iter().any(|l| l.starts_with("plan/")) {
            parts.push("plan".into());
        }
        if self.lanes.iter().any(|l| l.starts_with("test/")) {
            parts.push("none (test lane)".into());
        }
        parts.extend(self.lanes.iter().filter(|l| !["api-key/", "plan/", "test/"].iter().any(|p| l.starts_with(p))).cloned());
        parts.join(" + ")
    }

    /// The name and the harness, without the effort (the chart's label).
    pub fn name_with_harness(&self) -> String {
        if self.house || self.harness.is_empty() || self.harness == "stand-in" {
            self.name.clone()
        } else {
            format!("{} · {}", self.name, self.harness)
        }
    }

    /// The lanes (login routes) the cell was played through: "api-key/claude, plan/claude".
    pub fn lane_text(&self) -> String {
        if self.house { "house bot".into() } else { self.lanes.iter().cloned().collect::<Vec<_>>().join(", ") }
    }

    /// "Opus 5.5 · medium · Claude Code": two harnesses are two players, so the harness is in the name.
    pub fn display_name(&self) -> String {
        let mut n = self.name.clone();
        if let Some(e) = &self.effort {
            n = format!("{n} · {e}");
        }
        if !self.house && !self.harness.is_empty() && self.harness != "stand-in" {
            n = format!("{n} · {}", self.harness);
        }
        n
    }

    /// The harness with the versions its matches recorded: "Claude Code 2.1.300".
    pub fn harness_text(&self) -> String {
        if self.house {
            return "—".into();
        }
        let v: Vec<&str> = self.harness_versions.iter().map(String::as_str).filter(|v| !v.is_empty()).collect();
        if v.is_empty() {
            self.harness.clone()
        } else if v.len() == 1 && self.harness.ends_with(&format!(" {}", v[0])) {
            self.harness.clone()
        } else {
            format!("{} {}", self.harness, v.join(", "))
        }
    }
}

pub struct Played {
    pub id: String,
    pub page: String,
    pub names: [String; 2],
    pub keys: [String; 2],
    pub score: [i64; 2],
    pub label: String,
    /// Each round's winner (0 = A, 1 = B, None = a draw).
    pub winners: Vec<Option<usize>>,
    pub ended: String,
    pub test: bool,
    /// The experiment the match belongs to: its deal and pack (see `experiment_key`).
    pub experiment: String,
    /// What the experiment's key leaves out, as the match recorded it: the engine, the guest and the price file.
    pub versions: [String; 3],
}

/// The cell a side plays as (design 5.2 and the neutral harness design 7.2): its harness, model and effort, or the
/// house bot. The harness splits players; the lane (API key or plan) does not, and is a column.
pub fn cell_key(spec: &Value) -> String {
    let s = |k: &str| spec.get(k).and_then(Value::as_str).unwrap_or("");
    let Some(h) = Harness::of_spec(spec) else {
        return format!("house:{}", s("bot"));
    };
    match spec.get("effort").and_then(Value::as_str) {
        Some(e) => format!("{}:{}:{e}", h.key, s("model")),
        None => format!("{}:{}", h.key, s("model")),
    }
}

/// The key a cell had before the harness was part of it (lane, model, effort): a ratings file written then names its
/// cells this way.
pub fn legacy_cell_key(spec: &Value) -> String {
    let s = |k: &str| spec.get(k).and_then(Value::as_str).unwrap_or("");
    match spec.get("effort").and_then(Value::as_str) {
        Some(e) => format!("{}:{}:{e}", s("lane"), s("model")),
        None => format!("{}:{}", s("lane"), s("model")),
    }
}

/// A deal as one string with its keys in order and its `note` (prose) left out, for `deal_hash`.
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(&m[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The first 8 hex digits of the SHA-256 of the deal a match recorded, as canonical JSON without its `note`: two deals
/// with the same name and different numbers (battles, limits, prices) have different hashes.
pub fn deal_hash(deal: &Value) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut d = deal.as_object()?.clone();
    d.remove("note");
    let mut text = String::new();
    canonical(&Value::Object(d), &mut text);
    Some(Sha256::digest(text.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect())
}

/// The experiment of a match (its match.json): the deal's name, the pack's id and a hash of the deal as the match
/// recorded it (`bb1/48df4e53c836abe2/9c1d04aa`). Ratings and costs from matches of different deals (other limits,
/// other prices, a different number of battles) or other packs (other instructions) are not comparable. The engine, the
/// guest and the price file stay out of the key until the v1 freeze, since every engine fix changes them; a report
/// warns when matches of one experiment differ in them (`experiment_notes`).
pub fn experiment_key(m: &Value) -> String {
    let deal = m["deal"]["name"].as_str().unwrap_or("?");
    let pack = m["versions"]["pack"].as_str().unwrap_or("");
    let mut key = deal.to_string();
    if !pack.is_empty() {
        key = format!("{key}/{pack}");
    }
    if let Some(h) = deal_hash(&m["deal"]) {
        key = format!("{key}/{h}");
    }
    key
}

/// Whether `want` names the experiment `key`: its whole key, or the front of it up to a `/` (the deal's name, or the
/// deal's name and the pack's id).
pub fn names_experiment(key: &str, want: &str) -> bool {
    key == want || key.strip_prefix(want).is_some_and(|rest| rest.starts_with('/'))
}

/// Which matches a report may combine.
#[derive(Clone, Debug, Default)]
pub struct Choice {
    /// Only the matches of this experiment: the full key (`bb1/48df4e53c836abe2`) or just the deal's name.
    pub experiment: Option<String>,
    /// Combine matches of different experiments anyway; the report says so.
    pub mixed: bool,
}

/// The match folders a report uses, and what was left out.
#[derive(Debug, Default)]
pub struct Selected {
    pub dirs: Vec<PathBuf>,
    /// The match id of each folder in `dirs`.
    pub ids: Vec<String>,
    /// (match id, why) of each folder left out.
    pub left_out: Vec<(String, String)>,
    /// The experiments of the folders used, with their match counts.
    pub experiments: BTreeMap<String, usize>,
}

impl Choice {
    /// Reads `--experiment KEY` and `--mixed` from `args` at `i`; returns how many arguments it took (0: not ours).
    pub fn take(&mut self, args: &[String], i: usize) -> Result<usize, String> {
        match args[i].as_str() {
            "--mixed" => {
                self.mixed = true;
                Ok(1)
            }
            "--experiment" => {
                self.experiment = Some(args.get(i + 1).cloned().ok_or("--experiment KEY")?);
                Ok(2)
            }
            _ => Ok(0),
        }
    }
}

/// The folders of `dirs` that make one experiment. Matches on a test deal (stand-ins, made-up prices) are left out when
/// there are others; folders of several experiments are refused unless `choice` names one or allows a mix.
pub fn select(dirs: &[PathBuf], choice: &Choice) -> Result<Selected, String> {
    let mut all: Vec<(PathBuf, String, String, bool)> = vec![];
    for d in dirs {
        let m = read_host_json(d, "match.json").unwrap_or(Value::Null);
        let id = read_host_json(d, "result.json").ok().and_then(|r| r["id"].as_str().map(String::from)).unwrap_or_else(|| d.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
        all.push((d.clone(), id, experiment_key(&m), m["deal"]["test"].as_bool().unwrap_or(false)));
    }
    let mut out = Selected::default();
    let mut keep: Vec<(PathBuf, String, String, bool)> = vec![];
    if let Some(want) = &choice.experiment {
        for a in all {
            if names_experiment(&a.2, want) {
                keep.push(a);
            } else {
                out.left_out.push((a.1, format!("experiment {}, not {want}", a.2)));
            }
        }
        if keep.is_empty() {
            let mut have: Vec<String> = out.left_out.iter().filter_map(|(_, w)| w.strip_prefix("experiment ")?.split(',').next().map(String::from)).collect();
            have.sort();
            have.dedup();
            return Err(format!("no match belongs to the experiment {want}; the folders have: {}", have.join(", ")));
        }
    } else if !choice.mixed && all.iter().any(|a| !a.3) {
        for a in all {
            if a.3 {
                out.left_out.push((a.1, "test deal (stand-ins, made-up prices)".into()));
            } else {
                keep.push(a);
            }
        }
    } else {
        keep = all;
    }
    for a in &keep {
        *out.experiments.entry(a.2.clone()).or_default() += 1;
    }
    if out.experiments.len() > 1 && !choice.mixed {
        let list: Vec<String> = out.experiments.iter().map(|(k, n)| format!("  {k} ({n} match{})", if *n == 1 { "" } else { "es" })).collect();
        return Err(format!(
            "these match folders are from {} different experiments (deal and pack); their ratings and costs are not comparable:\n{}\nPick one with --experiment KEY (a deal's name or the full key), or pass --mixed to combine them anyway (the report then says so).",
            out.experiments.len(),
            list.join("\n")
        ));
    }
    out.ids = keep.iter().map(|a| a.1.clone()).collect();
    out.dirs = keep.into_iter().map(|a| a.0).collect();
    Ok(out)
}

/// The match folders under `dir` (each with a result.json), oldest first.
pub fn match_dirs(dir: &Path) -> Vec<PathBuf> {
    // a link in the folder (`latest`) is not a match of its own
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter_map(|p| Some((read_host_json(&p, "result.json").ok()?["ended"].as_str().unwrap_or_default().to_string(), p)))
        .collect();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// A flag such as `break-3: money` names a limit (one word); others (`kept the previous script…`) are notes.
pub(crate) fn limit_of(flag: &str) -> Option<String> {
    let (_, what) = flag.split_once(": ")?;
    (!what.contains(' ')).then(|| what.to_string())
}

pub(crate) fn wld(v: [u32; 3]) -> String {
    format!("{}-{}-{}", v[0], v[1], v[2])
}

pub(crate) fn money(v: f64) -> String {
    if v >= 10.0 {
        format!("${v:.1}")
    } else {
        format!("${v:.2}")
    }
}

pub(crate) fn thousands(v: f64) -> String {
    let n = v.round() as i64;
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("−{out}")
    } else {
        out
    }
}

/// What one phase (the build, or a break) cost a side: its main turn and its load-check retry together.
#[derive(Debug, PartialEq)]
pub struct PhaseCost {
    pub name: String,
    pub usd: f64,
    pub time_s: f64,
    pub paused_s: f64,
    pub held_s: f64,
}

/// The phases of a side from its result.json rows, one entry a phase. A retry runs on its phase's ledger, so its row
/// holds the phase's money so far, the main turn's included: a phase's money is its last row's, not the rows' sum.
/// Each turn has its own clock, so time, pauses and holds add.
pub fn phase_costs(rows: &[Value]) -> Vec<PhaseCost> {
    let mut out: Vec<PhaseCost> = vec![];
    for p in rows {
        let name = p["phase"].as_str().unwrap_or("");
        let at = match out.iter().position(|c| c.name == name) {
            Some(i) => i,
            None => {
                out.push(PhaseCost { name: name.to_string(), usd: 0.0, time_s: 0.0, paused_s: 0.0, held_s: 0.0 });
                out.len() - 1
            }
        };
        let c = &mut out[at];
        c.usd = p["ledger"]["usd"].as_f64().unwrap_or(0.0);
        c.time_s += p["time_s"].as_f64().unwrap_or(0.0);
        c.paused_s += p["paused_s"].as_f64().unwrap_or(0.0);
        c.held_s += p["held_s"].as_f64().unwrap_or(0.0);
    }
    out
}

/// Practice battles from a side's arena log (`arena: played N`), else the records kept in its `work/practice` (a
/// lower bound: series keep none).
fn practice(side: &Path) -> (u32, bool) {
    let log = read_host_text(side, "logs/arena.log", READ_MAX).unwrap_or_default();
    let counted: Vec<u32> = log.lines().filter_map(|l| l.strip_prefix("arena: played ")?.split(' ').next()?.parse().ok()).collect();
    if !counted.is_empty() || log.contains("counts practice battles") {
        return (counted.iter().sum(), false);
    }
    // work/ is the model's: a link there must not take the count outside the match folder.
    let kept = crate::hostfile::host_dir(side, "work/practice").and_then(|d| std::fs::read_dir(d).map_err(|e| e.to_string())).map(|d| d.count() as u32).unwrap_or(0);
    (kept, kept > 0)
}

/// Every cell and every match of the folders (oldest first), counted from result.json, match.json, the rounds'
/// summary.json and the sides' arena logs.
pub fn count(dirs: &[PathBuf]) -> Result<(BTreeMap<String, Cell>, Vec<Played>), String> {
    let mut cells: BTreeMap<String, Cell> = BTreeMap::new();
    let mut played = vec![];
    for dir in dirs {
        let res = read_host_json(dir, "result.json").map_err(|e| format!("{}: {e}", dir.display()))?;
        let m = read_host_json(dir, "match.json").unwrap_or(Value::Null);
        let rated = res["label"].as_str() == Some("rated");
        let id = res["id"].as_str().map(String::from).unwrap_or_else(|| dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
        let winner = match res["winner"].as_str() {
            Some("A") => Some(0),
            Some("B") => Some(1),
            _ => None,
        };
        let rounds: Vec<Value> = res["rounds"].as_array().cloned().unwrap_or_default();
        let mut names = [String::new(), String::new()];
        let mut keys = [String::new(), String::new()];
        for (i, slot) in ["A", "B"].iter().enumerate() {
            let s = &res["sides"][*slot];
            let spec = crate::harness::side_spec(s, &m["sides"][*slot]);
            let (name, effort, _how) = side_names(&spec);
            names[i] = match &effort {
                Some(e) => format!("{name} · {e}"),
                None => name.clone(),
            };
            keys[i] = cell_key(&spec);
            let c = cells.entry(keys[i].clone()).or_default();
            c.name = name;
            c.effort = effort;
            c.house = spec["kind"].as_str() == Some("house");
            c.legacy_keys.insert(legacy_cell_key(&spec));
            if let Some(h) = Harness::of_spec(&spec) {
                c.harness = h.cell_label();
                c.harness_versions.insert(h.shown_version().to_string());
                let lane = spec["lane"].as_str().unwrap_or("").to_string();
                if lane.starts_with("api-key/") && !c.house {
                    c.spent_api += s["usd"].as_f64().unwrap_or(0.0);
                }
                c.lanes.insert(lane);
            }
            // the match's line names the harness too: Opus 5.5 in two harnesses is two players
            names[i] = c.display_name();
            c.played += 1;
            let label = s["label"].as_str().unwrap_or("");
            let completed = matches!(label, "completed" | "house");
            if !c.house {
                c.spent += s["usd"].as_f64().unwrap_or(0.0);
            }
            if completed {
                c.completed += 1;
                if !c.house {
                    c.usd.push(s["usd"].as_f64().unwrap_or(0.0));
                }
            } else {
                c.failures.push(label.to_string());
            }
            for f in s["flags"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                c.flags.push((id.clone(), f.to_string()));
                if let Some(l) = limit_of(f) {
                    *c.limits.entry(l).or_default() += 1;
                }
            }
            // The means of cost and time are over completed sides: a side that failed at its build has no breaks, and one
            // that was void has a clock of its own, so both would pull the means toward nothing (design 5.5).
            if !c.house && completed {
                for p in phase_costs(s["phases"].as_array().map(Vec::as_slice).unwrap_or(&[])) {
                    if p.name == "build" {
                        c.build_usd.push(p.usd);
                        c.build_s.push(p.time_s);
                    } else {
                        c.break_usd.push(p.usd);
                        c.break_s.push(p.time_s);
                    }
                    c.paused_s += p.paused_s;
                    c.held_s += p.held_s;
                }
                let (n, floor) = practice(&dir.join("sides").join(slot));
                c.practice += n;
                c.practice_floor |= floor;
            }
            // Scripts, Grounded, Size and Running are means over completed sides too (design 5.5): a failed side's tool log
            // and partial work are listed under Completed, not averaged in.
            if !c.house && completed {
                let mut versions: Vec<(String, PathBuf)> = vec![];
                for x in s["scripts"].as_array().into_iter().flatten() {
                    let (Some(p), sha) = (x["script"].as_str(), x["sha256"].as_str().unwrap_or("")) else { continue };
                    if p.starts_with("house:") || versions.last().is_some_and(|v| !sha.is_empty() && v.0 == sha) {
                        continue;
                    }
                    // a path from result.json that leaves the folder or is a link is left out
                    if let Ok(f) = crate::hostfile::host_file(dir, p) {
                        versions.push((sha.to_string(), f));
                    }
                }
                if !versions.is_empty() {
                    c.scripts.push(versions.into_iter().map(|v| v.1).collect());
                }
                c.sides.push(crate::diag::side(dir, &res, slot));
            }
            if completed {
                c.running.add(&crate::diag::side_running(dir, &res, slot));
            }
            if !rated {
                continue;
            }
            c.matches[match winner {
                Some(w) if w == i => 0,
                Some(_) => 1,
                None => 2,
            }] += 1;
            let mut lost_before = false;
            for r in &rounds {
                let (idx, pts) = match r["winner"].as_str() {
                    Some(x) if x == *slot => (0, 1.0),
                    Some(_) => (1, 0.0),
                    None => (2, 0.5),
                };
                c.rounds[idx] += 1;
                let bucket = if r["round"].as_i64() == Some(1) { &mut c.first } else { &mut c.later };
                bucket[0] += pts;
                bucket[1] += 1.0;
                if lost_before {
                    c.bounce[0] += pts;
                    c.bounce[1] += 1.0;
                }
                lost_before = idx == 1;
            }
        }
        let d = serde_json::json!({"id": id});
        played.push(Played {
            page: crate::viewer::page_name(&d, dir),
            id,
            names,
            keys,
            score: [res["score"]["A"].as_i64().unwrap_or(0), res["score"]["B"].as_i64().unwrap_or(0)],
            label: res["label"].as_str().unwrap_or("").to_string(),
            winners: rounds
                .iter()
                .map(|r| match r["winner"].as_str() {
                    Some("A") => Some(0),
                    Some("B") => Some(1),
                    _ => None,
                })
                .collect(),
            ended: res["ended"].as_str().unwrap_or("").chars().take(10).collect(),
            test: m["deal"]["test"].as_bool().unwrap_or(false),
            experiment: experiment_key(&m),
            versions: [
                m["versions"]["engine_sha256"].as_str().unwrap_or("").to_string(),
                m["versions"]["guest_sha256"].as_str().unwrap_or("").to_string(),
                m["versions"]["prices"].as_str().unwrap_or("").to_string(),
            ],
        });
    }
    Ok((cells, played))
}

/// Limits hit by two or more runs in the season: the test is too big (design 5.6).
pub fn limits_too_big(cells: &BTreeMap<String, Cell>) -> Vec<(String, u32)> {
    let mut all: BTreeMap<String, u32> = BTreeMap::new();
    for c in cells.values() {
        for (k, n) in &c.limits {
            *all.entry(k.clone()).or_default() += n;
        }
    }
    all.into_iter().filter(|(_, n)| *n >= 2).collect()
}

pub(crate) fn pct_or_dash(v: Option<f64>) -> String {
    v.map(|b| format!("{:.0}%", b * 100.0)).unwrap_or("—".into())
}

pub(crate) fn signed(d: f64) -> String {
    let r = d.round();
    format!("{}{}", if r > 0.0 { "+" } else if r < 0.0 { "−" } else { "" }, r.abs())
}

/// What the zero of the scale is, in plain words (the `zero` of a ratings file).
pub(crate) fn zero_text(zero: Option<&str>) -> &'static str {
    match zero {
        Some("still") => "0 is the house bot still",
        Some("house") => "the house bots' ratings are fixed (still = 0)",
        _ => "no house bot is in these matches, so 0 is only the prior's centre and the ratings are relative to each other",
    }
}

/// What the interval of a rating is, in plain words. The coverage numbers come from `ladder`'s ignored test
/// `interval_coverage_by_matches` (a cell 300 points above the fixed player, 5 rounds a match, 200 runs each).
pub(crate) fn interval_text(resamples: u64) -> String {
    format!(
        "Intervals are the middle 95% of {resamples} refits on matches drawn with replacement (a bootstrap over matches). The 95% is the aim, not a promise: in a simulation of 2, 5, 10, 20 and 40 matches the interval held the true rating 44%, 86%, 89%, 93% and 95% of the time. One match gives no interval"
    )
}

/// The rating column of a cell: the rating, its interval, and the number of matches it rests on. `matches` is None when
/// the ratings file does not count them (a made-up file).
pub(crate) fn rating_text(rating: Option<f64>, lo: Option<f64>, hi: Option<f64>, fixed: bool, matches: Option<u64>) -> String {
    let Some(r) = rating else { return "—".into() };
    if fixed {
        return format!("{} (fixed)", thousands(r));
    }
    match (lo, hi, matches) {
        (_, _, Some(1)) => format!("{} (one match: no interval)", thousands(r)),
        (Some(lo), Some(hi), n) if lo != hi => match n {
            Some(n) => format!("{} ({}–{}; {n} matches)", thousands(r), thousands(lo), thousands(hi)),
            None => format!("{} ({}–{})", thousands(r), thousands(lo), thousands(hi)),
        },
        (_, _, Some(n)) => format!("{} (all {n} matches gave the same result: no interval)", thousands(r)),
        _ => thousands(r),
    }
}

/// Rating points above the zero for each dollar of one side. It only means something when the zero is a house bot
/// (the ratio changes if the zero moves) and the cell rates above it (below it, spending more would look better).
pub(crate) fn per_dollar(rating: Option<f64>, usd: Option<f64>, zero: Option<&str>) -> Option<f64> {
    if zero == Some("mean") {
        return None;
    }
    match (rating, usd) {
        (Some(r), Some(u)) if r > 0.0 && u > 0.0 => Some(r / u),
        _ => None,
    }
}

/// Which of the (rating, dollars) points nothing beats on both axes: no other point has a rating at least as high for at
/// most the same money, and is better in one.
pub fn frontier(points: &[(f64, f64)]) -> Vec<bool> {
    points.iter().map(|p| !points.iter().any(|q| q.0 >= p.0 && q.1 <= p.1 && (q.0 > p.0 || q.1 < p.1))).collect()
}

pub(crate) fn minutes(s: f64) -> String {
    if s >= 90.0 {
        format!("{:.0} min", s / 60.0)
    } else {
        format!("{s:.0} s")
    }
}

/// A count of tokens or ops: 950, 2.0 k, 21 k, 1.4 M.
pub(crate) fn count_k(v: f64) -> String {
    if v < 1000.0 {
        format!("{v:.0}")
    } else if v < 10_000.0 {
        format!("{:.1} k", v / 1e3)
    } else if v < 1e6 {
        format!("{:.0} k", v / 1e3)
    } else if v < 1e7 {
        format!("{:.2} M", v / 1e6)
    } else {
        format!("{:.0} M", v / 1e6)
    }
}

/// The mean at each position over lists of different lengths.
fn mean_at(lists: &[Vec<f64>]) -> Vec<f64> {
    let n = lists.iter().map(Vec::len).max().unwrap_or(0);
    (0..n).map(|i| Cell::mean(&lists.iter().filter_map(|l| l.get(i).copied()).collect::<Vec<_>>()).unwrap_or(0.0)).collect()
}

fn dots(v: &[f64], f: impl Fn(f64) -> String) -> String {
    if v.is_empty() {
        "—".into()
    } else {
        v.iter().map(|x| f(*x)).collect::<Vec<_>>().join(" · ")
    }
}

/// Design 5.7's Grounded, Running and Size for one cell, as plain text (the page escapes it). A cell of several sides
/// shows means at each position.
pub struct DiagText {
    pub read_first: String,
    pub tested: String,
    /// Errors · soft stops · restarts a battle, and a round (a round is the sum of its battles).
    pub running: String,
    pub running_round: String,
    pub ops: String,
    pub lines: String,
    pub changed: String,
    pub context: String,
}

pub fn diag_text(c: &Cell) -> DiagText {
    let dash = || "—".to_string();
    let sides = &c.sides;
    let logged = sides.iter().any(crate::diag::Side::logged);
    let sum = |f: fn(&crate::diag::Side) -> [u32; 2]| sides.iter().map(f).fold([0, 0], |a, b| [a[0] + b[0], a[1] + b[1]]);
    let unseen: u32 = sides.iter().map(|s| s.unseen).sum();
    let unseen = if unseen > 0 { format!(" ({unseen} unseen)") } else { String::new() };
    let ground = |v: [u32; 2], what: &str| {
        if sides.is_empty() {
            dash()
        } else if !logged {
            "no tool log".into()
        } else if v[1] == 0 {
            format!("no edit seen{unseen}")
        } else {
            format!("{} of {} {what}{unseen}", v[0], v[1])
        }
    };
    let r = &c.running;
    let each = |n: u64, of: u32| n as f64 / of.max(1) as f64;
    let line = |of: u32, dead: u32| {
        if of == 0 {
            dash()
        } else {
            let dead = if dead > 0 { format!(" · dead in {dead} of {of}") } else { String::new() };
            format!("{:.1} · {:.1} · {:.1}{dead}", each(r.errors, of), each(r.soft_stops, of), each(r.restarts, of))
        }
    };
    let (running, running_round) = (line(r.battles, r.dead_battles), line(r.rounds, r.dead_rounds));
    let ops = match r.ops_median_max() {
        Some((m, x)) => format!("{} · {} ({:.0}%)", count_k(m as f64), count_k(x as f64), x as f64 * 100.0 / crate::sandbox::Limits::BB1.tick_ops as f64),
        None => dash(),
    };
    let f = |l: &Vec<u32>| l.iter().map(|x| *x as f64).collect::<Vec<f64>>();
    let lines = match sides.iter().filter(|s| !s.lines.is_empty()).collect::<Vec<_>>().as_slice() {
        [] => dash(),
        [one] => one.lines.iter().map(u32::to_string).collect::<Vec<_>>().join(" → "),
        many => {
            let first = Cell::mean(&many.iter().map(|s| s.lines[0] as f64).collect::<Vec<_>>()).unwrap_or(0.0);
            let last = Cell::mean(&many.iter().map(|s| *s.lines.last().unwrap() as f64).collect::<Vec<_>>()).unwrap_or(0.0);
            format!("{first:.0} → {last:.0} (mean of {})", many.len())
        }
    };
    let one = sides.len() == 1;
    let num = |x: f64| if one { format!("{x:.0}") } else { format!("{x:.1}") };
    let changed = dots(&mean_at(&sides.iter().map(|s| f(&s.changed)).collect::<Vec<_>>()), num);
    let ctx: Vec<Vec<f64>> = sides.iter().map(|s| s.context.iter().filter_map(|(_, c)| c.map(|c| c as f64)).collect()).collect();
    let context = dots(&mean_at(&ctx), count_k);
    DiagText { read_first: ground(sum(crate::diag::Side::read_first), "breaks"), tested: ground(sum(crate::diag::Side::tested), "phases"), running, running_round, ops, lines, changed, context }
}

/// A small line under a cell's name in the diagnostics tables: the sides they leave out (design 5.5).
fn left_out_html(c: &Cell) -> String {
    c.left_out_text().map(|t| format!("<small>{}</small>", html_escape(&t))).unwrap_or_default()
}

/// The cost and time of one model cell as text (design 5.3), for the page and the Markdown report. Dollars, times, pauses
/// and practice are per completed side; the real charge is everything the cell's sides spent, failed and void ones too.
pub struct CostText {
    pub usd: String,
    pub build_usd: String,
    pub break_usd: String,
    pub charge: String,
    pub build_s: String,
    pub break_s: String,
    pub paused: String,
    pub held: String,
    pub practice: String,
}

pub fn cost_text(c: &Cell) -> CostText {
    let dash = || "—".to_string();
    let sides = c.completed as f64;
    let per_side = |v: f64| if c.completed == 0 { dash() } else { minutes(v / sides) };
    CostText {
        usd: c.usd_per_side().map(money).unwrap_or_else(dash),
        build_usd: Cell::mean(&c.build_usd).map(money).unwrap_or_else(dash),
        break_usd: Cell::mean(&c.break_usd).map(money).unwrap_or_else(dash),
        charge: c.charge(),
        build_s: Cell::mean(&c.build_s).map(minutes).unwrap_or_else(dash),
        break_s: Cell::mean(&c.break_s).map(minutes).unwrap_or_else(dash),
        paused: per_side(c.paused_s),
        held: per_side(c.held_s),
        practice: if c.completed == 0 { dash() } else { format!("{}{}", if c.practice_floor { "≥ " } else { "" }, thousands(c.practice as f64 / sides)) },
    }
}

/// What the cost table's numbers count (the footnote under it, plain text).
pub const COST_NOTE: &str = "Dollars at list price from the gateway's token counts and the dated price file, never the CLI's own figure; a plan is priced the same way, on paper. $ per side, Build $, Break $, the times, Paused · held and Practice battles are means over the cell's completed sides: a refused, no-script, stalled or void side is left out of them and listed under Completed. Real charge is what all the cell's sides spent, those too. Paused and held: per side (held = our own cap stopped both clocks). Practice battles: per side, from the arena's log (≥: only the records kept could be counted). The three numbers are never added together.";

/// The gauntlet score of every script version, per side ("30% → 32%; 28%"), from the ratings file.
pub fn versions_text(ratings: Option<&Value>, key: &str) -> String {
    let Some(v) = ratings.and_then(|r| r["cells"][key]["gauntlet_versions"].as_array()) else { return "—".into() };
    let sides: Vec<String> = v.iter().map(|s| s.as_array().into_iter().flatten().filter_map(Value::as_f64).map(|x| format!("{:.0}%", x * 100.0)).collect::<Vec<_>>().join(" → ")).filter(|s| !s.is_empty()).collect();
    if sides.is_empty() {
        "—".into()
    } else {
        sides.join("; ")
    }
}

/// The page, with every match linked to its replay page.
pub fn page(dirs: &[PathBuf], ratings: Option<&Value>, title: &str) -> Result<String, String> {
    page_in(dirs, ratings, title, None)
}

/// The note on top of a season page or report: the experiments the matches come from and what was left out.
/// Plain text, one string a line. A note that starts as `is_warning` says is a warning.
pub fn experiment_notes(played: &[Played], ratings: Option<&Value>) -> Vec<String> {
    let mut by: BTreeMap<&str, usize> = BTreeMap::new();
    for p in played {
        *by.entry(p.experiment.as_str()).or_default() += 1;
    }
    let mut v = vec![];
    if by.len() > 1 {
        let list: Vec<String> = by.iter().map(|(k, n)| format!("{k} ({n})")).collect();
        v.push(format!("Mixed experiments: {}. Ratings and costs from different deals or packs are not comparable; a cell that played in more than one is one row here.", list.join(", ")));
    } else if let Some((k, n)) = by.iter().next() {
        v.push(format!("Experiment {k}: {n} match{}.", if *n == 1 { "" } else { "es" }));
    }
    // What the key leaves out: matches of one experiment may still differ in the engine, the guest and the prices.
    for (i, what) in ["engine", "guest", "price file"].iter().enumerate() {
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for p in played.iter().filter(|p| !p.versions[i].is_empty()) {
            *seen.entry(p.versions[i].as_str()).or_default() += 1;
        }
        if seen.len() > 1 {
            let list: Vec<String> = seen.iter().map(|(k, n)| format!("{} ({n})", if i < 2 { &k[..k.len().min(12)] } else { k })).collect();
            v.push(format!("Differing {what}: {}. These matches are one experiment, but the {what} changed between them; compare their results with care.", list.join(", ")));
        }
    }
    if let Some(r) = ratings {
        if let Some(why) = ratings_mismatch(r, played) {
            v.push(format!("The ratings file does not match these matches: {why}. Its ratings are for other matches; run `battlebench report` again."));
        }
    }
    let left: Vec<&Value> = ratings.and_then(|r| r["left_out"].as_array()).into_iter().flatten().collect();
    if !left.is_empty() {
        let list: Vec<String> = left.iter().map(|l| format!("{} ({})", l["id"].as_str().unwrap_or("?"), l["why"].as_str().unwrap_or("?"))).collect();
        v.push(format!("Left out of the ratings: {}.", list.join(", ")));
    }
    if let Some(apart) = ratings.and_then(|r| r["apart"].as_array()).filter(|a| !a.is_empty()) {
        let list: Vec<String> = apart.iter().map(|g| g.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).collect();
        v.push(format!("Cells that never met, even through other cells: {}. Their ratings cannot be compared with each other.", list.join(" | ")));
    }
    v
}

/// Whether a note of `experiment_notes` is a warning (the page and the report set it apart).
pub fn is_warning(note: &str) -> bool {
    note.starts_with("Mixed") || note.starts_with("Differing") || note.starts_with("The ratings file")
}

/// The match ids a ratings file says it was fitted from (`match_ids`), sorted; None for a file that doesn't list them.
pub fn ratings_ids(r: &Value) -> Option<Vec<String>> {
    let mut v: Vec<String> = r["match_ids"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
    v.sort();
    Some(v)
}

/// Why `ratings` was not fitted from exactly `played` (None: it was, or it is a file that doesn't say, such as a ladder
/// made from house-bot series or the made-up example).
pub fn ratings_mismatch(ratings: &Value, played: &[Played]) -> Option<String> {
    let have = ratings_ids(ratings)?;
    let mut want: Vec<String> = played.iter().map(|p| p.id.clone()).collect();
    want.sort();
    if have == want {
        return None;
    }
    let extra = have.iter().filter(|i| !want.contains(i)).count();
    let missing = want.iter().filter(|i| !have.contains(i)).count();
    Some(format!("it was fitted from {} match{}, {extra} not in this page's {} and {missing} of them missing from it", have.len(), if have.len() == 1 { "" } else { "es" }, want.len()))
}

/// A ratings file written before the harness was part of the cell key names its cells by lane (`api-key/claude:model:
/// effort`). Its entry is read as the cell's when the file has no entry under the new key and exactly one of the cell's old
/// keys has one (the same harness through two lanes was two cells then: which one is the player is not for this to guess).
pub fn upgrade_ratings(ratings: &Value, cells: &BTreeMap<String, Cell>) -> Value {
    let mut r = ratings.clone();
    let Some(file) = ratings["cells"].as_object() else { return r };
    for (key, c) in cells.iter().filter(|(_, c)| !c.house) {
        if file.contains_key(key) {
            continue;
        }
        let old: Vec<&String> = c.legacy_keys.iter().filter(|k| file.contains_key(*k)).collect();
        if let [one] = old.as_slice() {
            r["cells"][key.as_str()] = file[*one].clone();
        }
    }
    r
}

/// The page. With `out` (the folder the page goes to) a match is a link only when its replay page is there.
pub fn page_in(dirs: &[PathBuf], ratings: Option<&Value>, title: &str, out: Option<&Path>) -> Result<String, String> {
    let (cells, played) = count(dirs)?;
    let upgraded = ratings.map(|r| upgrade_ratings(r, &cells));
    let ratings = upgraded.as_ref();
    let rating = |key: &str, k: &str| ratings.and_then(|r| r["cells"][key][k].as_f64());
    let made_up = ratings.is_some_and(|r| r["made_up"].as_bool() == Some(true));

    // The rows: rated cells by rating, then the rest.
    let mut rows: Vec<(&String, &Cell)> = cells.iter().collect();
    rows.sort_by(|a, b| {
        let ra = rating(a.0, "rating").unwrap_or(f64::NEG_INFINITY);
        let rb = rating(b.0, "rating").unwrap_or(f64::NEG_INFINITY);
        rb.total_cmp(&ra).then(a.0.cmp(b.0))
    });

    let mut h = String::new();
    write!(
        h,
        "<!doctype html>\n<!-- {canary} -->\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"dark\"><title>{t}</title><style>{fonts}{CSS}</style></head><body><main>\
         <header><span class=\"mark\" aria-hidden=\"true\">✦</span><b>Battle Bench</b><span class=\"meta\">{t}</span></header>",
        t = html_escape(title),
        fonts = fonts_css(),
        canary = crate::record::CANARY,
    )
    .unwrap();
    match ratings {
        Some(_) if made_up => h.push_str("<p class=\"note\">The ratings, their intervals and the Build column are <b>made-up numbers</b>, to show the page's shape. The other columns are counted from the match folders below.</p>"),
        Some(r) => {
            write!(
                h,
                "<p class=\"note\">Ratings fitted {} from {} rounds of {} rated matches; {}. {}.</p>",
                html_escape(r["fitted"].as_str().unwrap_or("")),
                r["rounds"].as_u64().unwrap_or(0),
                r["matches"].as_u64().unwrap_or(0),
                html_escape(zero_text(r["zero"].as_str())),
                html_escape(&interval_text(r["resamples"].as_u64().unwrap_or(0))),
            )
            .unwrap();
        }
        None => h.push_str("<p class=\"note\">No ratings file: the rating columns are empty until the ladder has been fitted.</p>"),
    }
    for n in experiment_notes(&played, ratings) {
        write!(h, "<p class=\"note{}\">{}</p>", if is_warning(&n) { " warn" } else { "" }, html_escape(&n)).unwrap();
    }
    if played.iter().any(|p| p.test) {
        h.push_str("<p class=\"note\">Matches on a test deal (stand-ins and house bots) play the real rules with limits in seconds; their dollars are made-up test prices.</p>");
    }
    let too_big = limits_too_big(&cells);
    if !too_big.is_empty() {
        let list: Vec<String> = too_big.iter().map(|(k, n)| format!("<b>{}</b> ({n} runs)", html_escape(k))).collect();
        write!(h, "<p class=\"note warn\">Limits hit by two or more runs: {}. By the limits rule (design 5.6) the test is too big: the next version makes it smaller.</p>", list.join(", ")).unwrap();
    }

    // The table (5.8).
    h.push_str("<section><h2 class=\"cap\">The table</h2><div class=\"scroll\"><table><thead><tr><th>Cell</th><th>Harness</th><th>Rating (interval)</th><th>Matches W-L-D</th><th>Rounds W-L-D</th><th>$ per side</th><th>Points per $ (above still)</th><th>Build</th><th>Adapt</th><th>Completed</th><th>Limits hit</th></tr></thead><tbody>");
    let mut points = vec![];
    let zero = ratings.and_then(|r| r["zero"].as_str());
    for (key, c) in &rows {
        let r = rating(key, "rating");
        let (lo, hi) = (rating(key, "lo"), rating(key, "hi"));
        let usd = c.usd_per_side();
        let per = per_dollar(r, usd, zero).map(thousands).unwrap_or("—".into());
        let adapt = c.adapt().map(signed).unwrap_or("—".into());
        let fails = if c.failures.is_empty() { String::new() } else { format!(" <span class=\"t3\">({})</span>", html_escape(&c.failures.join(", "))) };
        let limits = if c.limits.is_empty() { "—".into() } else { c.limits.iter().map(|(k, n)| if *n > 1 { format!("{k} ×{n}") } else { k.clone() }).collect::<Vec<_>>().join(", ") };
        let name = match &c.effort {
            Some(e) => format!("{} <span class=\"t3\">· {}</span>", html_escape(&c.name), html_escape(e)),
            None => html_escape(&c.name),
        };
        write!(
            h,
            "<tr><td><b>{name}</b><small>{lane}</small></td><td data-l=\"Harness\">{harness}</td><td class=\"num\" data-l=\"Rating (interval)\">{rt}</td><td class=\"num\" data-l=\"Matches W-L-D\">{}</td><td class=\"num\" data-l=\"Rounds W-L-D\">{}</td><td class=\"num\" data-l=\"$ per side\">{}</td><td class=\"num\" data-l=\"Points per $ (above still)\">{per}</td><td class=\"num\" data-l=\"Build\">{}</td><td class=\"num\" data-l=\"Adapt\">{adapt}</td><td data-l=\"Completed\">{} of {}{fails}</td><td data-l=\"Limits hit\">{}</td></tr>",
            wld(c.matches),
            wld(c.rounds),
            usd.map(money).unwrap_or("—".into()),
            pct_or_dash(rating(key, "build")),
            c.completed,
            c.played,
            html_escape(&limits),
            lane = html_escape(&c.lane_text()),
            harness = html_escape(&c.harness_text()),
            rt = html_escape(&rating_text(r, lo, hi, ratings.is_some_and(|x| x["cells"][key.as_str()]["fixed"].as_bool() == Some(true)), rating(key, "groups").map(|n| n as u64))),
        )
        .unwrap();
        if let (Some(r), Some(u)) = (r, usd) {
            if u > 0.0 {
                points.push((c.name_with_harness(), c.effort.clone(), r, lo.unwrap_or(r), hi.unwrap_or(r), u));
            }
        }
    }
    h.push_str("</tbody></table></div><p class=\"foot\">Rating: Bradley–Terry on the Elo scale over every round of every rated match; 0 is the house bot <i>still</i>. The interval is a bootstrap over matches; with few matches it holds the true rating less often than 95% of the time. Points per $ = rating points above still ÷ mean dollars per side; it is left empty for a cell at or below still, and when no house bot anchors the scale, because the ratio changes with where the zero is. Build = the gauntlet score of the round-1 script. Adapt = round win rate in rounds 2–5 minus round 1, in points. Completed counts failed sides (refused, no-script, stalled, void) out of the averages; their labels are in brackets. The table is bb1 only.</p></section>");

    // Raw performance and performance per dollar, side by side (5.4).
    if rows.iter().any(|(k, _)| rating(k, "rating").is_some()) {
        h.push_str("<section><h2 class=\"cap\">Raw and per dollar, side by side</h2><div class=\"pair\">");
        h.push_str(&ranks_raw(&rows, &rating));
        h.push_str(&ranks_per_dollar(&rows, &rating, zero));
        h.push_str("</div><p class=\"foot\">Left: the rating with its interval (house bots are the fixed yardstick). Right: rating points above still per dollar of the cell's own side; house bots cost nothing and are left out, and so is a cell at or below still. Cost is never folded into the rating; the chart below shows which cells nothing beats on both.</p></section>");
    }

    // The chart (5.4): rating against dollars per side, log scale, the cells nothing beats on both axes marked.
    h.push_str("<section><h2 class=\"cap\">Rating against dollars per side</h2>");
    if points.is_empty() {
        h.push_str("<p class=\"foot\">No cell has both a rating and a cost yet.</p>");
    } else {
        // Two drawings, one for wide screens and one for phones, so the text stays readable on both.
        h.push_str(&chart(&points, ratings, 720.0, 400.0, "wide"));
        h.push_str(&chart(&points, ratings, 360.0, 300.0, "narrow"));
    }
    h.push_str("</section>");

    // Cost and time (5.3), model sides only.
    let models: Vec<&(&String, &Cell)> = rows.iter().filter(|(_, c)| !c.house).collect();
    if !models.is_empty() {
        h.push_str("<section><h2 class=\"cap\">Cost and time per side</h2><div class=\"scroll\"><table><thead><tr><th>Cell</th><th>$ per side</th><th>Build $</th><th>Break $</th><th>Real charge</th><th>Build time</th><th>Break time</th><th>Paused · held</th><th>Practice battles</th></tr></thead><tbody>");
        for (_, c) in &models {
            let t = cost_text(c);
            write!(
                h,
                "<tr><td><b>{}</b></td><td class=\"num\" data-l=\"$ per side\">{}</td><td class=\"num\" data-l=\"Build $\">{}</td><td class=\"num\" data-l=\"Break $\">{}</td><td data-l=\"Real charge\">{}</td><td class=\"num\" data-l=\"Build time\">{}</td><td class=\"num\" data-l=\"Break time\">{}</td><td class=\"num\" data-l=\"Paused · held\">{} · {}</td><td class=\"num\" data-l=\"Practice battles\">{}</td></tr>",
                html_escape(&c.display_name()),
                t.usd,
                t.build_usd,
                t.break_usd,
                html_escape(&t.charge),
                t.build_s,
                t.break_s,
                t.paused,
                t.held,
                t.practice,
            )
            .unwrap();
        }
        write!(h, "</tbody></table></div><p class=\"foot\">{}</p></section>", html_escape(COST_NOTE)).unwrap();
    }

    // Diagnostics (5.7), beside the rating, never in it: two tables, each with the rating beside it for reading.
    let rating_text = |key: &str| match rating(key, "rating") {
        Some(r) => thousands(r),
        None => "—".into(),
    };
    h.push_str("<section><h2 class=\"cap\">Diagnostics</h2><p class=\"foot\">Shown beside the rating, never in it (design 5.7). The rating is repeated here only to read them against.</p><h3 class=\"sub\">The scripts</h3><div class=\"scroll\"><table><thead><tr><th>Cell</th><th>Rating</th><th>Build</th><th>General</th><th>Gauntlet by version</th><th>Adapt</th><th>Bounce-back</th></tr></thead><tbody>");
    for (key, c) in &rows {
        write!(
            h,
            "<tr><td><b>{}</b>{}</td><td class=\"num t3\" data-l=\"Rating\">{}</td><td class=\"num\" data-l=\"Build\">{}</td><td class=\"num\" data-l=\"General\">{}</td><td class=\"num full\" data-l=\"Gauntlet by version\">{}</td><td class=\"num\" data-l=\"Adapt\">{}</td><td class=\"num\" data-l=\"Bounce-back\">{}</td></tr>",
            html_escape(&c.display_name()),
            left_out_html(c),
            rating_text(key),
            pct_or_dash(rating(key, "build")),
            rating(key, "general").map(|g| signed(g * 100.0)).unwrap_or("—".into()),
            html_escape(&versions_text(ratings, key)),
            c.adapt().map(signed).unwrap_or("—".into()),
            pct_or_dash(c.bounce_back()),
        )
        .unwrap();
    }
    h.push_str("</tbody></table></div><p class=\"foot\">Build: the gauntlet score of the first script (the six house bots on every gauntlet map, both sides, draws half). General: the last script's score minus the first's, in points. Every number in these three tables is over the cell's completed sides: a side that failed (refused, no-script, stalled, void) is left out and named under its cell. Gauntlet by version: every script version that played, in order; a version is played on the gauntlet once, whatever side or match hands it in again. Bounce-back: the win rate in the round after a lost round.</p>");
    h.push_str("<h3 class=\"sub\">How it worked</h3><div class=\"scroll\"><table><thead><tr><th>Cell</th><th>Rating</th><th>Read the record first</th><th>Battled after the last edit</th><th>Errors · soft stops · restarts a battle</th><th>Errors · soft stops · restarts a round</th><th>Ops a tick: median · largest</th></tr></thead><tbody>");
    let diags: Vec<DiagText> = rows.iter().map(|(_, c)| diag_text(c)).collect();
    for ((key, c), d) in rows.iter().zip(&diags) {
        write!(
            h,
            "<tr><td><b>{}</b>{}</td><td class=\"num t3\" data-l=\"Rating\">{}</td><td class=\"full\" data-l=\"Read the record first\">{}</td><td class=\"full\" data-l=\"Battled after the last edit\">{}</td><td class=\"num full\" data-l=\"Errors · soft stops · restarts a battle\">{}</td><td class=\"num full\" data-l=\"Errors · soft stops · restarts a round\">{}</td><td class=\"num full\" data-l=\"Ops a tick: median · largest\">{}</td></tr>",
            html_escape(&c.display_name()),
            left_out_html(c),
            rating_text(key),
            html_escape(&d.read_first),
            html_escape(&d.tested),
            html_escape(&d.running),
            html_escape(&d.running_round),
            html_escape(&d.ops),
        )
        .unwrap();
    }
    h.push_str("</tbody></table></div><p class=\"foot\">Grounded, from the side's tool log: in how many breaks with an edit the model read that round's record before its first edit of tank.js, and in how many phases with an edit it battled (arena battle, series or ghost) after its last edit. Unseen: the script changed but no edit was in the log. Running: ticks that ended in an error, a soft stop (out of ops) or a restart (the hard stop), as a mean per battle and per round (a round is the sum of its three battles); ops a tick against the 100 M budget.</p>");
    h.push_str("<h3 class=\"sub\">Size</h3><div class=\"scroll\"><table><thead><tr><th>Cell</th><th>Rating</th><th>Lines in tank.js</th><th>Lines changed per break</th><th>Context per phase</th></tr></thead><tbody>");
    for ((key, c), d) in rows.iter().zip(&diags) {
        write!(
            h,
            "<tr><td><b>{}</b>{}</td><td class=\"num t3\" data-l=\"Rating\">{}</td><td class=\"num full\" data-l=\"Lines in tank.js\">{}</td><td class=\"num full\" data-l=\"Lines changed per break\">{}</td><td class=\"num full\" data-l=\"Context per phase\">{}</td></tr>",
            html_escape(&c.display_name()),
            left_out_html(c),
            rating_text(key),
            html_escape(&d.lines),
            html_escape(&d.changed),
            html_escape(&d.context),
        )
        .unwrap();
    }
    h.push_str("</tbody></table></div><p class=\"foot\">Lines of each script version that played, in order; lines added and removed between one round's script and the next; the largest context of one request in the build and in each break, in tokens (from the gateway's ledger).</p></section>");

    // Failures and flags (5.5, 5.6).
    let flagged: Vec<(&String, &Cell)> = rows.iter().filter(|(_, c)| !c.flags.is_empty()).map(|(k, c)| (*k, *c)).collect();
    if !flagged.is_empty() {
        h.push_str("<section><h2 class=\"cap\">Flags</h2><ul class=\"flags\">");
        for (_, c) in &flagged {
            for (id, f) in &c.flags {
                write!(h, "<li><b>{}</b> <span class=\"t3\">{}</span> {}</li>", html_escape(&c.display_name()), html_escape(id), html_escape(f)).unwrap();
            }
        }
        h.push_str("</ul><p class=\"foot\">A limit's name (time, money, window-out) means the run used all of it: not a failure, its script played. Held: our own cap stopped both clocks. Kept the previous script: a break whose hand-in did not count.</p></section>");
    }

    // The matches.
    h.push_str("<section><h2 class=\"cap\">Matches</h2><ul class=\"matches\">");
    for p in played.iter().rev() {
        let pips: String = p
            .winners
            .iter()
            .map(|w| match w {
                Some(0) => "<i class=\"a\"></i>",
                Some(_) => "<i class=\"b\"></i>",
                None => "<i></i>",
            })
            .collect();
        // Only `battlebench view` makes a match's page, and this page is made apart from it: link what is there.
        let (open, close, note) = match out {
            Some(o) if !o.join(&p.page).is_file() => ("<div style=\"padding:10px 0\">".to_string(), "</div>", " · no replay page yet (battlebench view)"),
            _ => (format!("<a href=\"{}\">", html_escape(&p.page)), "</a>", ""),
        };
        write!(
            h,
            "<li>{open}<span class=\"who\"><span class=\"dot a\"></span>{a} <b class=\"num\">{} : {}</b> {b}<span class=\"dot b\"></span></span><span class=\"sub\"><span class=\"pips\">{pips}</span>{label} · {ended} · {id}{note}</span>{close}</li>",
            p.score[0],
            p.score[1],
            a = html_escape(&p.names[0]),
            b = html_escape(&p.names[1]),
            label = html_escape(&p.label),
            ended = html_escape(&p.ended),
            id = html_escape(&p.id),
        )
        .unwrap();
    }
    h.push_str("</ul></section></main></body></html>\n");
    Ok(h)
}

type RatingOf<'a> = dyn Fn(&str, &str) -> Option<f64> + 'a;

/// The cells by rating: a dot on its interval, on one scale from the lowest end to the highest.
fn ranks_raw(rows: &[(&String, &Cell)], rating: &RatingOf) -> String {
    let rated: Vec<(&String, &Cell, f64, f64, f64)> = rows
        .iter()
        .filter_map(|(k, c)| {
            let r = rating(k, "rating")?;
            Some((*k, *c, r, rating(k, "lo").unwrap_or(r), rating(k, "hi").unwrap_or(r)))
        })
        .collect();
    let lo = rated.iter().map(|x| x.3).fold(0.0, f64::min);
    let hi = rated.iter().map(|x| x.4).fold(0.0, f64::max).max(lo + 1.0);
    let at = |v: f64| (v - lo) / (hi - lo) * 100.0;
    let mut s = String::from("<div><h3>Rating (interval)</h3><ol class=\"bars\">");
    for (_, c, r, l, u) in &rated {
        write!(
            s,
            "<li><span class=\"nm\">{}</span><span class=\"track\"><i class=\"zero\" style=\"left:{:.1}%\"></i><i class=\"iv\" style=\"left:{:.1}%;width:{:.1}%\"></i><i class=\"pt{}\" style=\"left:{:.1}%\"></i></span><span class=\"v num\">{}</span></li>",
            html_escape(&c.display_name()),
            at(0.0),
            at(*l),
            (at(*u) - at(*l)).max(0.0),
            if c.house { " house" } else { "" },
            at(*r),
            thousands(*r),
        )
        .unwrap();
    }
    s.push_str("</ol></div>");
    s
}

/// The model cells by rating points per dollar: a bar from 0.
fn ranks_per_dollar(rows: &[(&String, &Cell)], rating: &RatingOf, zero: Option<&str>) -> String {
    let mut per: Vec<(&Cell, f64)> = rows.iter().filter(|(_, c)| !c.house).filter_map(|(k, c)| Some((*c, per_dollar(rating(k, "rating"), c.usd_per_side(), zero)?))).collect();
    per.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top = per.iter().map(|x| x.1.abs()).fold(0.0, f64::max).max(1e-9);
    let mut s = String::from("<div><h3>Points per $ above still</h3><ol class=\"bars\">");
    if per.is_empty() {
        s.push_str("<li class=\"t3\">No cell has a cost and a rating above still yet.</li>");
    }
    for (c, v) in &per {
        write!(
            s,
            "<li><span class=\"nm\">{}</span><span class=\"track\"><i class=\"bar{}\" style=\"width:{:.1}%\"></i></span><span class=\"v num\">{}</span></li>",
            html_escape(&c.display_name()),
            if *v < 0.0 { " neg" } else { "" },
            v.abs() / top * 100.0,
            thousands(*v),
        )
        .unwrap();
    }
    s.push_str("</ol></div>");
    s
}

fn fonts_css() -> String {
    // The same embedded fonts as the match page, so the two look alike offline.
    let page = crate::viewer::base64(include_bytes!("../viewer/fonts/Geist.woff2"));
    format!("@font-face{{font-family:Geist;font-weight:100 900;src:url(data:font/woff2;base64,{page})format('woff2')}}\n")
}

/// The scatter: x = dollars per side (log), y = rating with its interval. A cell is on the front when no other cell
/// has a rating at least as high for at most the same money (and is better in one).
fn chart(points: &[(String, Option<String>, f64, f64, f64, f64)], ratings: Option<&Value>, w: f64, hgt: f64, class: &str) -> String {
    let (l, r, t, b) = (if w < 500.0 { 44.0 } else { 64.0 }, 16.0, 20.0, 48.0);
    let lo_usd = points.iter().map(|p| p.5).fold(f64::INFINITY, f64::min);
    let hi_usd = points.iter().map(|p| p.5).fold(0.0, f64::max);
    let (x0, x1) = ((lo_usd.log10() - 0.15).floor(), (hi_usd.log10() + 0.15).ceil());
    let mut y0 = points.iter().map(|p| p.3).fold(0.0, f64::min);
    let mut y1 = points.iter().map(|p| p.4).fold(0.0, f64::max);
    let pad = ((y1 - y0) * 0.08).max(20.0);
    y0 -= pad;
    y1 += pad;
    let step = [50.0, 100.0, 200.0, 250.0, 500.0, 1000.0].into_iter().find(|s| (y1 - y0) / s <= 7.0).unwrap_or(2000.0);
    let px = |u: f64| l + (u.log10() - x0) / (x1 - x0) * (w - l - r);
    let py = |v: f64| t + (y1 - v) / (y1 - y0) * (hgt - t - b);
    let mut s = String::new();
    write!(s, "<figure class=\"chart {class}\"><svg viewBox=\"0 0 {w} {hgt}\" role=\"img\" aria-label=\"Rating against dollars per side\">").unwrap();
    // Grid: decades and their 2 and 5, the rating steps.
    let mut d = x0;
    while d <= x1 {
        for m in [1.0, 2.0, 5.0] {
            let u = 10f64.powf(d) * m;
            if u.log10() > x1 + 1e-9 {
                break;
            }
            let x = px(u);
            write!(s, "<line class=\"g{}\" x1=\"{x:.1}\" x2=\"{x:.1}\" y1=\"{t}\" y2=\"{}\"/>", if m == 1.0 { "" } else { " minor" }, hgt - b).unwrap();
            let lbl = if u >= 1.0 { format!("${}", u) } else { format!("${}", (u * 100.0).round() / 100.0) };
            write!(s, "<text class=\"ax\" x=\"{x:.1}\" y=\"{}\" text-anchor=\"middle\">{lbl}</text>", hgt - b + 18.0).unwrap();
        }
        d += 1.0;
    }
    let mut v = (y0 / step).ceil() * step;
    while v <= y1 {
        let y = py(v);
        write!(s, "<line class=\"g{}\" x1=\"{l}\" x2=\"{}\" y1=\"{y:.1}\" y2=\"{y:.1}\"/><text class=\"ax\" x=\"{}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>", if v == 0.0 { " zero" } else { "" }, w - r, l - 8.0, y + 4.0, thousands(v)).unwrap();
        v += step;
    }
    let zero_note = match ratings {
        Some(r) if r["zero"].as_str() != Some("mean") => "still = 0",
        _ => "",
    };
    write!(s, "<text class=\"ax\" x=\"{}\" y=\"{:.1}\" text-anchor=\"end\">{zero_note}</text>", w - r - 4.0, py(0.0) - 6.0).unwrap();
    write!(s, "<text class=\"ax ttl\" x=\"{}\" y=\"{}\" text-anchor=\"middle\">Dollars per side (log scale)</text>", (l + w - r) / 2.0, hgt - 6.0).unwrap();
    // The front.
    let front = frontier(&points.iter().map(|p| (p.2, p.5)).collect::<Vec<_>>());
    let mut fp: Vec<&(String, Option<String>, f64, f64, f64, f64)> = points.iter().zip(&front).filter(|(_, f)| **f).map(|(p, _)| p).collect();
    fp.sort_by(|a, b| a.5.total_cmp(&b.5));
    if fp.len() > 1 {
        let mut path = String::new();
        for (i, p) in fp.iter().enumerate() {
            let (x, y) = (px(p.5), py(p.2));
            if i == 0 {
                write!(path, "M{x:.1} {y:.1}").unwrap();
            } else {
                write!(path, "H{x:.1}V{y:.1}").unwrap();
            }
        }
        write!(s, "<path class=\"front\" d=\"{path}\"/>").unwrap();
    }
    // Labels: beside their point, pushed apart when two would overlap.
    let mut labels: Vec<(f64, f64, f64, &str, String)> = vec![];
    for (p, f) in points.iter().zip(&front) {
        let (x, y) = (px(p.5), py(p.2));
        write!(s, "<line class=\"err\" x1=\"{x:.1}\" x2=\"{x:.1}\" y1=\"{:.1}\" y2=\"{:.1}\"/>", py(p.3), py(p.4)).unwrap();
        write!(s, "<circle class=\"pt{}\" cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"{}\"/>", if *f { " on" } else { "" }, if *f { 6.0 } else { 4.5 }).unwrap();
        let name = match &p.1 {
            Some(e) => format!("{} · {e}", p.0),
            None => p.0.clone(),
        };
        let anchor = if x > w * 0.6 { "end" } else { "start" };
        let dx = if anchor == "end" { -10.0 } else { 10.0 };
        labels.push((x + dx, y + 4.0, x, anchor, name));
    }
    labels.sort_by(|a, b| a.1.total_cmp(&b.1));
    for i in 1..labels.len() {
        for j in 0..i {
            if (labels[i].0 - labels[j].0).abs() < 150.0 && labels[i].1 - labels[j].1 < 15.0 {
                labels[i].1 = labels[j].1 + 15.0;
            }
        }
    }
    for (x, y, _, anchor, name) in &labels {
        write!(s, "<text class=\"lbl\" x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\">{}</text>", html_escape(name)).unwrap();
    }
    s.push_str("</svg><figcaption><span class=\"key on\"></span>Nothing beats these on both axes <span class=\"key\"></span>Others · bars are the intervals</figcaption></figure>");
    s
}

/// The ratings file beside the page, when it is there and was fitted from exactly `ids`; otherwise None, and one line
/// says why it was left out.
fn beside(file: &Path, ids: &[String]) -> Option<Value> {
    if !file.is_file() {
        return None;
    }
    let left_out = |why: String| {
        println!("left out {}: {why}", file.display());
        None
    };
    let r = match read_json(file) {
        Ok(r) => r,
        Err(e) => return left_out(e),
    };
    let Some(have) = ratings_ids(&r) else {
        return left_out("it does not list the matches it was fitted from; run `battlebench report` again, or pass it with --ratings".into());
    };
    let mut want = ids.to_vec();
    want.sort();
    if have != want {
        return left_out(format!("it was fitted from {} match{}, these are {}; run `battlebench report` again, or pass it with --ratings", have.len(), if have.len() == 1 { "" } else { "es" }, want.len()));
    }
    Some(r)
}

const USAGE: &str = "battlebench season [MATCH_DIR...] [--matches DIR] [--ratings FILE] [--title T] [--name FILE.html] [--out DIR]
                  [--experiment KEY] [--mixed]
    The season page (design 5.4, 5.8): the match folders given, else every match folder under DIR (default: the
    settings' \"matches\"). Ratings come from FILE (bb1-ratings/1), else from NAME-ratings.json beside the page
    (`battlebench report` writes it) when it was fitted from exactly these matches; without one the rating columns are empty. Written
    to --out (default: the settings' \"views\") as FILE.html (default season.html). A match is a link only when its
    replay page (`battlebench view`) is already in --out. The folders must be one experiment (a deal and a pack):
    matches on a test deal are left out when there are others, and several experiments are refused unless
    --experiment KEY names one (a deal's name or the full key) or --mixed combines them.";

pub fn main(args: &[String]) -> Result<(), String> {
    let (mut dirs, mut matches, mut ratings, mut title, mut name, mut out) = (vec![], None, None, "bb1 · season".to_string(), "season.html".to_string(), None);
    let mut choice = Choice::default();
    let mut i = 0;
    while i < args.len() {
        let took = choice.take(args, i)?;
        if took > 0 {
            i += took;
            continue;
        }
        let next = |i: usize| args.get(i + 1).cloned().ok_or(USAGE.to_string());
        match args[i].as_str() {
            "--matches" => matches = Some(PathBuf::from(next(i)?)),
            "--ratings" => ratings = Some(PathBuf::from(next(i)?)),
            "--title" => title = next(i)?,
            "--name" => name = next(i)?,
            "--out" => out = Some(PathBuf::from(next(i)?)),
            "-h" | "--help" => return Err(USAGE.into()),
            a if a.starts_with("--") => return Err(format!("season: unknown option {a}\n{USAGE}")),
            a => {
                dirs.push(PathBuf::from(a));
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    if dirs.is_empty() {
        let dir = match matches {
            Some(d) => d,
            None => {
                let root = crate::boxes::root();
                crate::boxes::Config::load(&root)?.path("/matches").unwrap_or(root.join("matches"))
            }
        };
        dirs = match_dirs(&dir);
    }
    let picked = select(&dirs, &choice).map_err(|e| format!("season: {e}"))?;
    for (id, why) in &picked.left_out {
        println!("left out {id}: {why}");
    }
    let dirs = picked.dirs;
    let out = crate::viewer::out_dir(out)?;
    // A ratings file from --ratings is used as given (the page warns when it names other matches). Without it, the one
    // `battlebench report` wrote beside the page, but only when it was fitted from exactly these matches.
    let ratings = match ratings {
        Some(p) => Some(read_json(&p)?),
        None => beside(&out.join(format!("{}-ratings.json", name.trim_end_matches(".html"))), &picked.ids),
    };
    let page = page_in(&dirs, ratings.as_ref(), &title, Some(&out))?;
    let file = crate::viewer::write_page(&out, &name, &page)?;
    println!("{} ({} matches, {} KB)", file.display(), dirs.len(), page.len().div_ceil(1024));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A retry runs on its phase's ledger: its row holds the phase's money so far, the main turn's included.
    #[test]
    fn a_retry_row_does_not_count_a_phase_twice() {
        let rows = [
            json!({"phase": "build", "turn": "main", "time_s": 1.4, "ledger": {"usd": 0.04}}),
            json!({"phase": "build", "turn": "retry", "time_s": 1.6, "ledger": {"usd": 0.08}, "paused_s": 2.0}),
            json!({"phase": "break-1", "turn": "main", "time_s": 5.0, "ledger": {"usd": 0.5}, "held_s": 1.0}),
        ];
        let p = phase_costs(&rows);
        assert_eq!(p.len(), 2);
        // Money: the phase's last row (0.08 is the main turn's 0.04 and the retry's 0.04). Time: each turn has its clock.
        assert_eq!((p[0].name.as_str(), p[0].usd, p[0].time_s, p[0].paused_s), ("build", 0.08, 3.0, 2.0));
        assert_eq!((p[1].name.as_str(), p[1].usd, p[1].held_s), ("break-1", 0.5, 1.0));
        assert_eq!(p.iter().map(|c| c.usd).sum::<f64>(), 0.58);
    }

    #[test]
    fn what_a_rating_says_it_rests_on() {
        assert_eq!(rating_text(Some(120.0), Some(80.0), Some(160.0), false, Some(6)), "120 (80–160; 6 matches)");
        assert_eq!(rating_text(Some(120.0), Some(120.0), Some(120.0), false, Some(1)), "120 (one match: no interval)");
        // Two matches with one outcome are not "one match".
        assert_eq!(rating_text(Some(450.0), Some(450.0), Some(450.0), false, Some(2)), "450 (all 2 matches gave the same result: no interval)");
        assert_eq!(rating_text(Some(0.0), Some(0.0), Some(0.0), true, Some(30)), "0 (fixed)");
        assert_eq!(rating_text(None, None, None, false, Some(3)), "—");
    }

    #[test]
    fn points_per_dollar_needs_an_anchored_zero_and_a_rating_above_it() {
        assert_eq!(per_dollar(Some(400.0), Some(2.0), Some("still")), Some(200.0));
        assert_eq!(per_dollar(Some(400.0), Some(2.0), None), Some(200.0));
        assert_eq!(per_dollar(Some(400.0), Some(2.0), Some("mean")), None);
        assert_eq!(per_dollar(Some(-100.0), Some(2.0), Some("still")), None);
        assert_eq!(per_dollar(Some(400.0), Some(0.0), Some("house")), None);
    }

    #[test]
    fn the_front_is_what_nothing_beats_on_both_axes() {
        // (rating, dollars): the third costs more than the first and rates less; the fourth ties the first's rating at more money.
        assert_eq!(frontier(&[(300.0, 1.0), (500.0, 5.0), (250.0, 2.0), (300.0, 3.0)]), vec![true, true, false, false]);
    }
}
