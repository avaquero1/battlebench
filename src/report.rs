//! `battlebench report`: the season report from a folder of matches (design 5): the Bradley–Terry ratings with their
//! bootstrap intervals, the gauntlet's Build and General, the ratings file (`bb1-ratings/1`), the season page and a
//! plain report in Markdown. `battlebench ladder` fits ratings alone, from matches or from house-bot series.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::gauntlet::{self, Cache};
use crate::ladder::{bootstrap, components, linked, too_close, Game, Rated};
use crate::load::read_json;
use crate::season::{self, money, pct_or_dash, per_dollar, rating_text, signed, thousands, wld, Cell, Choice, Played};

/// The bootstrap's seed: fixed, so the same matches always give the same intervals.
pub const SEED: u64 = 0x6262_315f_6c61_6464; // "bb1_ladd"

/// The rated games of the matches: every round of every rated match, grouped by match. Returns the players (cell
/// keys, in order of first appearance), the games and the number of rated matches.
pub fn games(played: &[Played]) -> (Vec<String>, Vec<Game>, usize) {
    let mut players: Vec<String> = vec![];
    let idx = |k: &str, players: &mut Vec<String>| match players.iter().position(|p| p == k) {
        Some(i) => i,
        None => {
            players.push(k.to_string());
            players.len() - 1
        }
    };
    let mut games = vec![];
    let mut rated = 0;
    for (m, p) in played.iter().enumerate() {
        if p.label != "rated" {
            continue;
        }
        rated += 1;
        let (a, b) = (idx(&p.keys[0], &mut players), idx(&p.keys[1], &mut players));
        for w in &p.winners {
            let score = match w {
                Some(0) => 1.0,
                Some(_) => 0.0,
                None => 0.5,
            };
            games.push(Game { a, b, score, group: m });
        }
    }
    (players, games, rated)
}

/// Fixed ratings from a ratings file (its `house:` cells), or `still` = 0 when it plays, else none. Returns the fixed
/// values and what the zero is.
pub fn fixed(players: &[String], house: Option<&Value>) -> (Vec<Option<f64>>, &'static str) {
    if let Some(h) = house {
        let f: Vec<Option<f64>> = players.iter().map(|p| if p.starts_with("house:") { h["cells"][p]["rating"].as_f64() } else { None }).collect();
        if f.iter().any(Option::is_some) {
            return (f, "house");
        }
    }
    if players.iter().any(|p| p == "house:still") {
        return (players.iter().map(|p| (p == "house:still").then_some(0.0)).collect(), "still");
    }
    (vec![None; players.len()], "mean")
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// The ratings file (bb1-ratings/1). A player with no chain of games to the zero gets no rating (`unlinked`).
pub fn ratings_file(players: &[String], games: &[Game], fixed: &[Option<f64>], r: &Rated, zero: &str, matches: usize, ids: Option<&[String]>, extra: &BTreeMap<String, Map<String, Value>>) -> Value {
    let link = linked(players.len(), games, fixed);
    let mut cells = Map::new();
    let mut unlinked = vec![];
    for (i, p) in players.iter().enumerate() {
        let mut groups: Vec<usize> = games.iter().filter(|g| g.a == i || g.b == i).map(|g| g.group).collect();
        groups.dedup();
        let mut c = Map::new();
        if link[i] {
            // One match gives no interval: the bootstrap would only weigh that match 0, 1 or 2 times and let the
            // prior move the rating, which is not spread in the data. lo = hi says "no interval", as for a fixed cell.
            let alone = groups.len() <= 1 && fixed[i].is_none();
            c.insert("rating".into(), json!(round1(r.rating[i])));
            c.insert("lo".into(), json!(round1(if alone { r.rating[i] } else { r.lo[i] })));
            c.insert("hi".into(), json!(round1(if alone { r.rating[i] } else { r.hi[i] })));
        } else {
            unlinked.push(p.clone());
        }
        if fixed[i].is_some() {
            c.insert("fixed".into(), json!(true));
        }
        c.insert("groups".into(), json!(groups.len()));
        cells.insert(p.clone(), Value::Object(c));
    }
    for (k, e) in extra {
        let c = cells.entry(k.clone()).or_insert_with(|| json!({}));
        for (f, v) in e {
            c[f] = v.clone();
        }
    }
    // Without a fixed player the zero is only the prior's centre: cells with no games between them, even through
    // others, sit on that scale apart, and their ratings cannot be compared.
    let apart: Vec<Vec<&str>> = if zero == "mean" {
        let groups = components(players.len(), games);
        if groups.len() > 1 { groups.iter().map(|g| g.iter().map(|&i| players[i].as_str()).collect()).collect() } else { vec![] }
    } else {
        vec![]
    };
    let mut file = json!({
        "format": "bb1-ratings/1",
        "made_up": false,
        "fitted": crate::runner::iso_now(),
        "method": "Bradley-Terry maximum likelihood on the Elo scale (400 points = 10 to 1), every round of every rated match, a draw half a win; a normal prior with SD 1,000 points around still keeps perfect records finite; 95% intervals from a bootstrap over matches (they hold the true rating less often than 95% of the time when a cell has few matches)",
        "zero": zero,
        "resamples": r.resamples,
        "matches": matches,
        "rounds": games.len(),
        "unlinked": unlinked,
        "apart": apart,
        "cells": cells,
    });
    // The matches the fit is from, so that a page made later can tell a file from other matches.
    if let Some(ids) = ids {
        let mut v = ids.to_vec();
        v.sort();
        file["match_ids"] = json!(v);
    }
    file
}

const USAGE: &str = "battlebench report [MATCH_DIR...] [--matches DIR] [--out DIR] [--name NAME] [--title T] [--house FILE]
                  [--gauntlet FILE|none] [--resamples 1000] [--threads 3] [--experiment KEY] [--mixed]
    The season report from the match folders given, else from every match folder under DIR (default: the settings'
    \"matches\"): the ratings (design 5.2) with bootstrap intervals, the gauntlet (5.7) for every script version a model
    side played (Build, General, each version's score; a script plays once), Grounded, Running and Size (5.7), cost per
    side (5.3), the failure and limit flags (5.5, 5.6), the table (5.8) and the chart (5.4). Writes NAME-ratings.json
    (bb1-ratings/1), NAME.md and NAME.html (default NAME: season) to --out (default: the settings' \"views\"); gauntlet
    results are kept in NAME-gauntlet.jsonl there. --house fixes the house bots' ratings from a ratings file
    (`battlebench ladder --series`); without it `still` is 0. The gauntlet set is FILE (default: the settings'
    \"gauntlet\"); none, or no set, leaves Build and General empty. The folders must be one experiment (a deal and a
    pack): matches on a test deal are left out when there are others, and several experiments are refused unless
    --experiment KEY names one (a deal's name or the full key) or --mixed combines them; the report then says so.";

pub fn main(args: &[String]) -> Result<(), String> {
    let mut dirs: Vec<PathBuf> = vec![];
    let mut opt: BTreeMap<&str, String> = BTreeMap::new();
    let mut choice = Choice::default();
    let mut i = 0;
    while i < args.len() {
        let took = choice.take(args, i)?;
        if took > 0 {
            i += took;
            continue;
        }
        match args[i].as_str() {
            o @ ("--matches" | "--out" | "--name" | "--title" | "--house" | "--gauntlet" | "--resamples" | "--threads") => {
                opt.insert(&o[2..], args.get(i + 1).cloned().ok_or(USAGE)?);
                i += 2;
                continue;
            }
            "-h" | "--help" => return Err(USAGE.into()),
            a if a.starts_with("--") => return Err(format!("report: unknown option {a}\n{USAGE}")),
            a => dirs.push(PathBuf::from(a)),
        }
        i += 1;
    }
    let root = crate::boxes::root();
    let cfg = crate::boxes::Config::load(&root)?;
    if dirs.is_empty() {
        let dir = opt.get("matches").map(PathBuf::from).or_else(|| cfg.path("/matches")).unwrap_or(root.join("matches"));
        dirs = season::match_dirs(&dir);
    }
    if dirs.is_empty() {
        return Err("report: no match folders".into());
    }
    let picked = season::select(&dirs, &choice).map_err(|e| format!("report: {e}"))?;
    for (id, why) in &picked.left_out {
        println!("left out {id}: {why}");
    }
    let dirs = picked.dirs.clone();
    let resamples: usize = opt.get("resamples").map(|s| s.parse().map_err(|_| "--resamples N")).transpose()?.unwrap_or(1000);
    let threads: usize = opt.get("threads").map(|s| s.parse().map_err(|_| "--threads N")).transpose()?.unwrap_or(3);
    if threads > 3 {
        return Err("at most 3 battles at once".into());
    }
    let name = opt.get("name").cloned().unwrap_or("season".into());
    let title = opt.get("title").cloned().unwrap_or("bb1 · season".into());
    let out = crate::viewer::out_dir(opt.get("out").map(PathBuf::from))?;
    let house = match opt.get("house").map(PathBuf::from).or_else(|| cfg.path("/house_ratings")) {
        Some(p) => Some(read_json(&p).map_err(|e| format!("{}: {e}", p.display()))?),
        None => None,
    };
    let set = match opt.get("gauntlet").map(String::as_str) {
        Some("none") => None,
        Some(f) => Some(PathBuf::from(f)),
        None => gauntlet::configured().filter(|p| p.is_file()),
    };
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let (cells, played) = season::count(&dirs)?;
    let (players, games, rated) = games(&played);
    let (fixed, zero) = fixed(&players, house.as_ref());
    let r = bootstrap(players.len(), &games, &fixed, resamples, SEED);

    // The gauntlet: every script version each side played (a script is played once: results are kept by its SHA-256).
    // Build = the first version's score, General = the last's minus the first's, means over sides.
    let mut extra: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (key, c) in &cells {
        let e = extra.entry(key.clone()).or_default();
        e.insert("diagnostics".into(), diagnostics(c));
        if !c.house {
            // the harness is a variable of the cell (neutral-harness design 7.2): which one, the versions its matches
            // recorded, and the lanes (login routes) it was played through
            e.insert("harness".into(), json!({"name": c.harness, "versions": c.harness_versions, "lanes": c.lanes}));
        }
    }
    let mut gauntlet_note = None;
    let r4 = |v: f64| (v * 10000.0).round() / 10000.0;
    if let Some(set) = &set {
        let mut cache = Cache::open(&out.join(format!("{name}-gauntlet.jsonl")), set)?;
        let t0 = std::time::Instant::now();
        let mut versions = 0;
        for (key, c) in &cells {
            if c.house || c.scripts.is_empty() {
                continue;
            }
            let (mut first, mut diff, mut all) = (vec![], vec![], vec![]);
            for side in &c.scripts {
                let shares: Vec<f64> = side.iter().map(|f| cache.score(f, threads).map(|s| s.share)).collect::<Result<_, _>>()?;
                versions += shares.len();
                first.push(shares[0]);
                diff.push(shares[shares.len() - 1] - shares[0]);
                all.push(shares.into_iter().map(r4).collect::<Vec<f64>>());
            }
            let e = extra.entry(key.clone()).or_default();
            e.insert("build".into(), json!(r4(Cell::mean(&first).unwrap_or(0.0))));
            e.insert("general".into(), json!(r4(Cell::mean(&diff).unwrap_or(0.0))));
            e.insert("gauntlet_sides".into(), json!(first.len()));
            e.insert("gauntlet_versions".into(), json!(all));
        }
        gauntlet_note = Some(format!("{} maps; {versions} script versions, {} played now, the rest kept ({:.0} s)", cache.maps(), cache.played, t0.elapsed().as_secs_f64()));
    }
    let mut ratings = ratings_file(&players, &games, &fixed, &r, zero, rated, Some(&played.iter().map(|p| p.id.clone()).collect::<Vec<_>>()), &extra);
    ratings["experiments"] = json!(picked.experiments);
    ratings["mixed"] = json!(picked.experiments.len() > 1);
    ratings["left_out"] = json!(picked.left_out.iter().map(|(id, why)| json!({"id": id, "why": why})).collect::<Vec<_>>());
    if let Some(set) = &set {
        let (maps, sha) = gauntlet::read_set(set)?;
        ratings["gauntlet"] = json!({"maps": maps.len(), "set_sha256": sha});
    }
    let rfile = out.join(format!("{name}-ratings.json"));
    std::fs::write(&rfile, serde_json::to_string_pretty(&ratings).unwrap() + "\n").map_err(|e| format!("{}: {e}", rfile.display()))?;
    let page = season::page_in(&dirs, Some(&ratings), &title, Some(&out))?;
    let html = crate::viewer::write_page(&out, &format!("{name}.html"), &page)?;
    let md = markdown(&title, &cells, &played, &ratings);
    let mdfile = out.join(format!("{name}.md"));
    std::fs::write(&mdfile, &md).map_err(|e| format!("{}: {e}", mdfile.display()))?;
    println!("{} matches ({rated} rated, {} rounds), {} players, {resamples} resamples", dirs.len(), games.len(), players.len());
    if let Some(n) = gauntlet_note {
        println!("gauntlet: {n}");
    }
    for f in [&rfile, &mdfile, &html] {
        println!("{}", f.display());
    }
    Ok(())
}

/// The report in Markdown: the table, the too-close pairs, cost, diagnostics, limits, flags and the matches.
pub fn markdown(title: &str, cells: &BTreeMap<String, Cell>, played: &[Played], ratings: &Value) -> String {
    let get = |k: &str, f: &str| ratings["cells"][k][f].as_f64();
    let mut rows: Vec<(&String, &Cell)> = cells.iter().collect();
    rows.sort_by(|a, b| get(b.0, "rating").unwrap_or(f64::NEG_INFINITY).total_cmp(&get(a.0, "rating").unwrap_or(f64::NEG_INFINITY)).then(a.0.cmp(b.0)));
    let mut s = String::new();
    writeln!(s, "# Battle Bench: {title}\n").unwrap();
    let zero = season::zero_text(ratings["zero"].as_str());
    writeln!(
        s,
        "Ratings fitted {} from {} rounds of {} rated matches ({} match folders); {zero}. Bradley–Terry on the Elo scale (400 points = odds of 10 to 1), a draw half a win (design 5.2). {}.\n",
        ratings["fitted"].as_str().unwrap_or(""),
        ratings["rounds"],
        ratings["matches"],
        played.len(),
        season::interval_text(ratings["resamples"].as_u64().unwrap_or(0)),
    )
    .unwrap();
    for n in season::experiment_notes(played, Some(ratings)) {
        writeln!(s, "{}{n}\n", if season::is_warning(&n) { "**Warning.** " } else { "" }).unwrap();
    }
    if played.iter().any(|p| p.test) {
        writeln!(s, "Matches on a test deal (stand-ins and house bots) have limits in seconds and made-up test prices.\n").unwrap();
    }
    writeln!(s, "## The table (design 5.8)\n").unwrap();
    writeln!(s, "| Cell | Harness | Rating (interval) | Matches W-L-D | Rounds W-L-D | $ per side | Points per $ (above still) | Build | Adapt | Completed | Limits hit |\n|---|---|---|---|---|---|---|---|---|---|---|").unwrap();
    for (k, c) in &rows {
        let fixed = ratings["cells"][k]["fixed"].as_bool() == Some(true);
        let rt = rating_text(get(k, "rating"), get(k, "lo"), get(k, "hi"), fixed, get(k, "groups").map(|n| n as u64));
        let per = per_dollar(get(k, "rating"), c.usd_per_side(), ratings["zero"].as_str()).map(thousands).unwrap_or("—".into());
        let fails = if c.failures.is_empty() { String::new() } else { format!(" ({})", c.failures.join(", ")) };
        let limits = if c.limits.is_empty() { "—".into() } else { c.limits.iter().map(|(k, n)| if *n > 1 { format!("{k} ×{n}") } else { k.clone() }).collect::<Vec<_>>().join(", ") };
        writeln!(
            s,
            "| {} | {} | {rt} | {} | {} | {} | {per} | {} | {} | {} of {}{fails} | {limits} |",
            c.display_name(),
            c.harness_text(),
            wld(c.matches),
            wld(c.rounds),
            c.usd_per_side().map(money).unwrap_or("—".into()),
            pct_or_dash(get(k, "build")),
            c.adapt().map(signed).unwrap_or("—".into()),
            c.completed,
            c.played,
        )
        .unwrap();
    }
    let rated: Vec<(&String, &Cell, f64, f64)> = rows.iter().filter_map(|(k, c)| Some((*k, *c, get(k, "lo")?, get(k, "hi")?))).collect();
    let close: Vec<String> = rated
        .windows(2)
        .filter(|w| w[0].2 != w[0].3 || w[1].2 != w[1].3)
        .filter(|w| too_close((w[0].2, w[0].3), (w[1].2, w[1].3)))
        .map(|w| format!("{} and {}", w[0].1.display_name(), w[1].1.display_name()))
        .collect();
    let unlinked: Vec<String> = ratings["unlinked"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(|k| cells.get(k)).map(Cell::display_name).collect();
    if !unlinked.is_empty() {
        writeln!(s, "\nNot rated: {} played no chain of rated matches to the scale's zero (each cell's anchor match against hunter makes that chain, design 5.2).", unlinked.join(", ")).unwrap();
    }
    writeln!(
        s,
        "\n{} A rule of thumb for reading the table, not a test of significance.\n",
        if close.is_empty() { "No two neighbours in the table have intervals that overlap by more than half.".to_string() } else { format!("Neighbours whose intervals overlap by more than half, so too close to call: {}.", close.join("; ")) }
    )
    .unwrap();
    writeln!(s, "The chart of design 5.4 (rating against dollars per side, log scale, the cells nothing beats on both axes marked) and the two rankings side by side are on the season page.\n").unwrap();

    let models: Vec<&(&String, &Cell)> = rows.iter().filter(|(_, c)| !c.house).collect();
    if !models.is_empty() {
        writeln!(s, "## Raw and per dollar (design 5.4)\n\n| Cell | Rating | $ per side | Points per $ (above still) |\n|---|---|---|---|").unwrap();
        let mut per: Vec<(String, f64, f64, f64)> = models.iter().filter_map(|(k, c)| Some((c.display_name(), get(k, "rating")?, c.usd_per_side()?, per_dollar(get(k, "rating"), c.usd_per_side(), ratings["zero"].as_str())?))).collect();
        per.sort_by(|a, b| b.3.total_cmp(&a.3));
        for (n, r, u, p) in &per {
            writeln!(s, "| {n} | {} | {} | {} |", thousands(*r), money(*u), thousands(*p)).unwrap();
        }
        writeln!(s, "\nPoints per $ = rating points above still ÷ mean dollars per side. A cell at or below still, or any cell when no house bot anchors the scale, is left out: the ratio changes with where the zero is, and below it spending more would look better.").unwrap();
        let priced: Vec<(&Cell, f64, f64)> = models.iter().filter_map(|(k, c)| Some((*c, get(k, "rating")?, c.usd_per_side().filter(|u| *u > 0.0)?))).collect();
        let front = season::frontier(&priced.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>());
        let on: Vec<String> = priced.iter().zip(&front).filter(|(_, f)| **f).map(|(p, _)| p.0.display_name()).collect();
        if !on.is_empty() {
            writeln!(s, "\nNothing beats these on both rating and cost: {}.", on.join(", ")).unwrap();
        }
        writeln!(s, "\n## Cost and time per side (design 5.3)\n\n| Cell | $ per side | Build $ | Break $ | Real charge | Build time | Break time | Paused · held | Practice battles |\n|---|---|---|---|---|---|---|---|---|").unwrap();
        for (_, c) in &models {
            let t = season::cost_text(c);
            writeln!(s, "| {} | {} | {} | {} | {} | {} | {} | {} · {} | {} |", c.display_name(), t.usd, t.build_usd, t.break_usd, t.charge, t.build_s, t.break_s, t.paused, t.held, t.practice).unwrap();
        }
        writeln!(s, "\n{}", season::COST_NOTE).unwrap();
        writeln!(s).unwrap();
    }
    let rt = |k: &str| get(k, "rating").map(thousands).unwrap_or("—".into());
    writeln!(s, "## Diagnostics (design 5.7)\n\nShown beside the rating, never in it; the rating is repeated only to read them against. Every number below is over the cell's completed sides: a side that failed (refused, no-script, stalled, void) is left out and named beside its cell.\n\n### The scripts\n\n| Cell | Rating | Build | General | Gauntlet by version | Adapt | Bounce-back |\n|---|---|---|---|---|---|---|").unwrap();
    for (k, c) in &rows {
        writeln!(
            s,
            "| {} | {} | {} | {} | {} | {} | {} |",
            c.name_with_left_out(),
            rt(k),
            pct_or_dash(get(k, "build")),
            get(k, "general").map(|g| signed(g * 100.0)).unwrap_or("—".into()),
            season::versions_text(Some(ratings), k),
            c.adapt().map(signed).unwrap_or("—".into()),
            pct_or_dash(c.bounce_back()),
        )
        .unwrap();
    }
    let diags: Vec<season::DiagText> = rows.iter().map(|(_, c)| season::diag_text(c)).collect();
    writeln!(s, "\n### How it worked\n\n| Cell | Rating | Read the record first | Battled after the last edit | Errors · soft stops · restarts a battle | Errors · soft stops · restarts a round | Ops a tick: median · largest |\n|---|---|---|---|---|---|---|").unwrap();
    for ((k, c), d) in rows.iter().zip(&diags) {
        writeln!(s, "| {} | {} | {} | {} | {} | {} | {} |", c.name_with_left_out(), rt(k), d.read_first, d.tested, d.running, d.running_round, d.ops).unwrap();
    }
    writeln!(s, "\nGrounded (from the tool log): breaks where the model read that round's record before its first edit of tank.js, and phases where it battled (arena battle, series or ghost) after its last edit; unseen = the script changed but no edit was in the log. Running: ticks that ended in an error, a soft stop or a restart, as a mean per battle and per round (a round is the sum of its three battles); ops a tick against the 100 M budget.").unwrap();
    writeln!(s, "\n### Size\n\n| Cell | Rating | Lines in tank.js | Lines changed per break | Context per phase |\n|---|---|---|---|---|").unwrap();
    for ((k, c), d) in rows.iter().zip(&diags) {
        writeln!(s, "| {} | {} | {} | {} | {} |", c.name_with_left_out(), rt(k), d.lines, d.changed, d.context).unwrap();
    }
    writeln!(s, "\nLines of each version that played; lines added and removed between one round's script and the next; the largest context of one request in the build and each break (tokens, from the gateway's ledger).").unwrap();
    if let Some(g) = ratings.get("gauntlet") {
        writeln!(s, "\nThe gauntlet: {} maps, every house bot, both sides (set sha256 {}).", g["maps"], &g["set_sha256"].as_str().unwrap_or("")[..12.min(g["set_sha256"].as_str().unwrap_or("").len())]).unwrap();
    } else {
        writeln!(s, "\nNo gauntlet set was given: Build and General are empty.").unwrap();
    }
    writeln!(s, "\n## Limits (design 5.6)\n").unwrap();
    let too_big = season::limits_too_big(cells);
    if too_big.is_empty() {
        writeln!(s, "No limit was hit by two or more runs.").unwrap();
    } else {
        for (k, n) in &too_big {
            writeln!(s, "- **{k}** was hit by {n} runs: by the limits rule the test is too big; the next version makes it smaller.").unwrap();
        }
    }
    writeln!(s, "\n## Failures and flags (design 5.5, 5.6)\n").unwrap();
    let mut any = false;
    for (_, c) in &rows {
        if !c.failures.is_empty() {
            // a side whose records were refused, or that went over its disk cap in a break, failed after its rounds were
            // played: that match is still rated
            let after = |f: &String| f == "records-refused" || f == "disk-cap";
            let rated = if c.failures.iter().all(after) {
                "those matches are still rated"
            } else if c.failures.iter().any(after) {
                "not rated in those matches, except where the records were refused or the disk cap was passed in a break"
            } else {
                "not rated in those matches"
            };
            writeln!(s, "- {}: completed {} of {} ({}); {rated}.", c.display_name(), c.completed, c.played, c.failures.join(", ")).unwrap();
            any = true;
        }
        for (id, f) in &c.flags {
            writeln!(s, "- {} in {id}: {f}", c.display_name()).unwrap();
            any = true;
        }
    }
    if !any {
        writeln!(s, "None.").unwrap();
    }
    writeln!(s, "\n## Matches\n").unwrap();
    for p in played {
        writeln!(s, "- {} ({}, {}): {} {} : {} {}", p.id, p.label, p.ended, p.names[0], p.score[0], p.score[1], p.names[1]).unwrap();
    }
    s
}

/// Design 5.7's Grounded, Running and Size of one cell, for the ratings file.
pub fn diagnostics(c: &Cell) -> Value {
    let r = &c.running;
    let per = |n: u64, of: u32| if of == 0 { Value::Null } else { json!((n as f64 / of as f64 * 10.0).round() / 10.0) };
    let (med, max) = r.ops_median_max().map_or((Value::Null, Value::Null), |(m, x)| (json!(m), json!(x)));
    // Design 5.5: every number here is over the completed sides; the failed ones are named beside them.
    let mut v = json!({
        "completed_sides": c.completed, "left_out": c.failures,
        "running": {
            "rounds": r.rounds, "battles": r.battles,
            "errors_a_battle": per(r.errors, r.battles), "soft_stops_a_battle": per(r.soft_stops, r.battles), "restarts_a_battle": per(r.restarts, r.battles), "dead_battles": r.dead_battles,
            "errors_a_round": per(r.errors, r.rounds), "soft_stops_a_round": per(r.soft_stops, r.rounds), "restarts_a_round": per(r.restarts, r.rounds), "dead_rounds": r.dead_rounds,
            "ops_median": med, "ops_max": max,
        },
    });
    if !c.house {
        let sum = |f: fn(&crate::diag::Side) -> [u32; 2]| c.sides.iter().map(f).fold([0, 0], |a, b| [a[0] + b[0], a[1] + b[1]]);
        v["grounded"] = json!({
            "logged": c.sides.iter().any(crate::diag::Side::logged),
            "read_first": sum(crate::diag::Side::read_first),
            "battled_after_last_edit": sum(crate::diag::Side::tested),
            "unseen": c.sides.iter().map(|s| s.unseen).sum::<u32>(),
        });
        v["size"] = json!(c.sides.iter().map(|s| json!({
            "lines": s.lines,
            "changed": s.changed,
            "context": s.context.iter().map(|(p, n)| json!({"phase": p, "tokens": n})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>());
    }
    v
}

const LADDER_USAGE: &str = "battlebench ladder [MATCH_DIR...] [--matches DIR] [--series FILE.jsonl,..] [--house FILE] [--resamples 1000]
                  [--out FILE] [--experiment KEY] [--mixed]
    Fits the ratings alone (design 5.2) and prints them. From match folders (every round of every rated match,
    bootstrap over matches), or from house-bot battles (`battlebench series --jsonl`: every battle a game, bootstrap
    over each pair's maps): the house bots' fixed ratings, still = 0. --out writes the bb1-ratings/1 file. Match folders
    are chosen as `battlebench report` chooses them (one experiment; --experiment KEY, --mixed).";

/// Games from `series --jsonl` lines: each battle is a game between `house:a` and `house:b`, grouped by pair and map.
pub fn series_games(files: &[PathBuf]) -> Result<(Vec<String>, Vec<Game>), String> {
    let mut players: Vec<String> = vec![];
    let mut groups: BTreeMap<(String, String, u64), usize> = BTreeMap::new();
    let mut games = vec![];
    for f in files {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).map_err(|e| format!("{}: {e}", f.display()))?;
            let (a, b) = (format!("house:{}", v["a"].as_str().unwrap_or("")), format!("house:{}", v["b"].as_str().unwrap_or("")));
            let mut idx = |k: &str| match players.iter().position(|p| p == k) {
                Some(i) => i,
                None => {
                    players.push(k.to_string());
                    players.len() - 1
                }
            };
            let (ia, ib) = (idx(&a), idx(&b));
            let n = groups.len();
            let group = *groups.entry((a, b, v["map"].as_u64().unwrap_or(0))).or_insert(n);
            let score = match v["winner"].as_i64() {
                Some(1) => 1.0,
                Some(0) => 0.5,
                _ => 0.0,
            };
            games.push(Game { a: ia, b: ib, score, group });
        }
    }
    Ok((players, games))
}

pub fn ladder_main(args: &[String]) -> Result<(), String> {
    let mut dirs: Vec<PathBuf> = vec![];
    let mut opt: BTreeMap<&str, String> = BTreeMap::new();
    let mut choice = Choice::default();
    let mut i = 0;
    while i < args.len() {
        let took = choice.take(args, i)?;
        if took > 0 {
            i += took;
            continue;
        }
        match args[i].as_str() {
            o @ ("--matches" | "--series" | "--house" | "--resamples" | "--out") => {
                opt.insert(&o[2..], args.get(i + 1).cloned().ok_or(LADDER_USAGE)?);
                i += 2;
                continue;
            }
            "-h" | "--help" => return Err(LADDER_USAGE.into()),
            a if a.starts_with("--") => return Err(format!("ladder: unknown option {a}\n{LADDER_USAGE}")),
            a => dirs.push(PathBuf::from(a)),
        }
        i += 1;
    }
    let resamples: usize = opt.get("resamples").map(|s| s.parse().map_err(|_| "--resamples N")).transpose()?.unwrap_or(1000);
    let house = opt.get("house").map(|p| read_json(Path::new(p))).transpose()?;
    let mut ids: Option<Vec<String>> = None;
    let (players, games, matches) = if let Some(s) = opt.get("series") {
        let files: Vec<PathBuf> = s.split(',').map(PathBuf::from).collect();
        let (p, g) = series_games(&files)?;
        (p, g, 0)
    } else {
        if dirs.is_empty() {
            let root = crate::boxes::root();
            let dir = opt.get("matches").map(PathBuf::from).or_else(|| crate::boxes::Config::load(&root).ok()?.path("/matches")).unwrap_or(root.join("matches"));
            dirs = season::match_dirs(&dir);
        }
        let picked = season::select(&dirs, &choice).map_err(|e| format!("ladder: {e}"))?;
        for (id, why) in &picked.left_out {
            println!("left out {id}: {why}");
        }
        let (_, played) = season::count(&picked.dirs)?;
        ids = Some(played.iter().map(|p| p.id.clone()).collect());
        games(&played)
    };
    if games.is_empty() {
        return Err("ladder: no rated rounds".into());
    }
    let (fixed, zero) = fixed(&players, house.as_ref());
    let r = bootstrap(players.len(), &games, &fixed, resamples, SEED);
    let mut order: Vec<usize> = (0..players.len()).collect();
    order.sort_by(|&a, &b| r.rating[b].total_cmp(&r.rating[a]));
    println!("{} games, {} players, {resamples} resamples; zero: {zero}", games.len(), players.len());
    let link = linked(players.len(), &games, &fixed);
    if zero == "mean" && components(players.len(), &games).len() > 1 {
        println!("note: some players never met, even through others: their ratings cannot be compared with each other");
    }
    for i in order.into_iter().filter(|&i| link[i]) {
        println!("{:<32} {:>7} ({} to {}){}", players[i], thousands(r.rating[i]), thousands(r.lo[i]), thousands(r.hi[i]), if fixed[i].is_some() { " fixed" } else { "" });
    }
    if let Some(out) = opt.get("out") {
        let mut v = ratings_file(&players, &games, &fixed, &r, zero, matches, ids.as_deref(), &BTreeMap::new());
        if opt.contains_key("series") {
            v["source"] = json!("house-bot battles (series); every battle a game, bootstrap over each pair's maps");
        }
        std::fs::write(out, serde_json::to_string_pretty(&v).unwrap() + "\n").map_err(|e| format!("{out}: {e}"))?;
        println!("{out}");
    }
    Ok(())
}
