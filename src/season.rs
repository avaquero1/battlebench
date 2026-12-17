//! `battlebench season`: the season page (design 5.4 and 5.8): the matches, the table and the chart of rating against
//! dollars per side. Plain HTML and SVG, no script.
//!
//! The ratings (and the gauntlet's Build column) come from a ratings file, `{"format": "bb1-ratings/1", "made_up":
//! bool, "cells": {"<cell>": {"rating", "lo", "hi", "build"}}}`, which the ladder writes. Everything else is counted
//! here from the match folders.

use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::load::read_json;
use crate::viewer::{cell_key, html_escape, side_names};

const CSS: &str = include_str!("../viewer/season.css");

#[derive(Default)]
struct Cell {
    name: String,
    effort: Option<String>,
    how: String,
    house: bool,
    played: u32,
    completed: u32,
    failures: Vec<String>,
    matches: [u32; 3], // won, lost, drawn (rated matches only)
    rounds: [u32; 3],
    usd: Vec<f64>,
    first: [f64; 2],  // round 1: wins (draws half), rounds
    later: [f64; 2],  // rounds 2-5
    limits: BTreeMap<String, u32>,
}

struct Played {
    id: String,
    page: String,
    names: [String; 2],
    score: [i64; 2],
    label: String,
    winners: Vec<Option<usize>>,
    ended: String,
    test: bool,
}

/// The match folders under `dir` (each with a result.json), oldest first.
pub fn match_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("result.json").is_file())
        .map(|p| (read_json(&p.join("result.json")).ok().and_then(|r| r["ended"].as_str().map(String::from)).unwrap_or_default(), p))
        .collect();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// A flag such as `break-3: money` names a limit (one word); others (`kept the previous script…`) are notes.
fn limit_of(flag: &str) -> Option<String> {
    let (_, what) = flag.split_once(": ")?;
    (!what.contains(' ')).then(|| what.to_string())
}

fn wld(v: [u32; 3]) -> String {
    format!("{}-{}-{}", v[0], v[1], v[2])
}

fn money(v: f64) -> String {
    if v >= 10.0 {
        format!("${v:.1}")
    } else {
        format!("${v:.2}")
    }
}

fn thousands(v: f64) -> String {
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

/// The page.
pub fn page(dirs: &[PathBuf], ratings: Option<&Value>, title: &str) -> Result<String, String> {
    let mut cells: BTreeMap<String, Cell> = BTreeMap::new();
    let mut played = vec![];
    for dir in dirs {
        let res = read_json(&dir.join("result.json")).map_err(|e| format!("{}: {e}", dir.display()))?;
        let m = read_json(&dir.join("match.json")).unwrap_or(Value::Null);
        let rated = res["label"].as_str() == Some("rated");
        let winner = match res["winner"].as_str() {
            Some("A") => Some(0),
            Some("B") => Some(1),
            _ => None,
        };
        let mut names = [String::new(), String::new()];
        for (i, slot) in ["A", "B"].iter().enumerate() {
            let s = &res["sides"][*slot];
            let spec = s.get("spec").or_else(|| m["sides"].get(*slot)).cloned().unwrap_or(Value::Null);
            let (name, effort, how) = side_names(&spec);
            names[i] = match &effort {
                Some(e) => format!("{name} · {e}"),
                None => name.clone(),
            };
            let c = cells.entry(cell_key(&spec)).or_default();
            c.name = name;
            c.effort = effort;
            c.how = how;
            c.house = spec["kind"].as_str() == Some("house");
            c.played += 1;
            let label = s["label"].as_str().unwrap_or("");
            if matches!(label, "completed" | "house") {
                c.completed += 1;
                if !c.house {
                    c.usd.push(s["usd"].as_f64().unwrap_or(0.0));
                }
            } else {
                c.failures.push(label.to_string());
            }
            for f in s["flags"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Some(l) = limit_of(f) {
                    *c.limits.entry(l).or_default() += 1;
                }
            }
            if !rated {
                continue;
            }
            c.matches[match winner {
                Some(w) if w == i => 0,
                Some(_) => 1,
                None => 2,
            }] += 1;
            for r in res["rounds"].as_array().into_iter().flatten() {
                let w = r["winner"].as_str();
                let (idx, pts) = match w {
                    Some(x) if x == *slot => (0, 1.0),
                    Some(_) => (1, 0.0),
                    None => (2, 0.5),
                };
                c.rounds[idx] += 1;
                let bucket = if r["round"].as_i64() == Some(1) { &mut c.first } else { &mut c.later };
                bucket[0] += pts;
                bucket[1] += 1.0;
            }
        }
        let id = res["id"].as_str().unwrap_or("match").to_string();
        let d = serde_json::json!({"id": id});
        played.push(Played {
            page: crate::viewer::page_name(&d, dir),
            id,
            names,
            score: [res["score"]["A"].as_i64().unwrap_or(0), res["score"]["B"].as_i64().unwrap_or(0)],
            label: res["label"].as_str().unwrap_or("").to_string(),
            winners: res["rounds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| match r["winner"].as_str() {
                    Some("A") => Some(0),
                    Some("B") => Some(1),
                    _ => None,
                })
                .collect(),
            ended: res["ended"].as_str().unwrap_or("").chars().take(10).collect(),
            test: m["deal"]["test"].as_bool().unwrap_or(false),
        });
    }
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
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"dark\"><title>{t}</title><style>{fonts}{CSS}</style></head><body><main>\
         <header><span class=\"mark\" aria-hidden=\"true\">✦</span><b>Battle Bench</b><span class=\"meta\">{t}</span></header>",
        t = html_escape(title),
        fonts = fonts_css(),
    )
    .unwrap();
    if made_up {
        h.push_str("<p class=\"note\">The ratings, their intervals and the Build column are <b>made-up numbers</b>, to show the page's shape. The other columns are counted from the match folders below.</p>");
    } else if ratings.is_none() {
        h.push_str("<p class=\"note\">No ratings file: the rating columns are empty until the ladder has been fitted.</p>");
    }
    if played.iter().any(|p| p.test) {
        h.push_str("<p class=\"note\">Matches on a test deal (stand-ins and house bots) play the real rules with limits in seconds; their dollars are made-up test prices.</p>");
    }

    // The table (5.8).
    h.push_str("<section><h2 class=\"cap\">The table</h2><div class=\"scroll\"><table><thead><tr><th>Cell</th><th>Rating (95%)</th><th>Matches W-L-D</th><th>Rounds W-L-D</th><th>$ per side</th><th>Points per $</th><th>Build</th><th>Adapt</th><th>Completed</th><th>Limits hit</th></tr></thead><tbody>");
    let mut points = vec![];
    for (key, c) in &rows {
        let r = rating(key, "rating");
        let (lo, hi) = (rating(key, "lo"), rating(key, "hi"));
        let usd = if c.usd.is_empty() { None } else { Some(c.usd.iter().sum::<f64>() / c.usd.len() as f64) };
        let per = match (r, usd) {
            (Some(r), Some(u)) if u > 0.0 => thousands(r / u),
            _ => "—".into(),
        };
        let adapt = if c.first[1] > 0.0 && c.later[1] > 0.0 {
            let d = 100.0 * (c.later[0] / c.later[1] - c.first[0] / c.first[1]);
            format!("{}{:.0}", if d > 0.0 { "+" } else if d < 0.0 { "−" } else { "" }, d.abs())
        } else {
            "—".into()
        };
        let fails = if c.failures.is_empty() { String::new() } else { format!(" <span class=\"t3\">({})</span>", html_escape(&c.failures.join(", "))) };
        let limits = if c.limits.is_empty() { "—".into() } else { c.limits.iter().map(|(k, n)| if *n > 1 { format!("{k} ×{n}") } else { k.clone() }).collect::<Vec<_>>().join(", ") };
        let name = match &c.effort {
            Some(e) => format!("{} <span class=\"t3\">· {}</span>", html_escape(&c.name), html_escape(e)),
            None => html_escape(&c.name),
        };
        write!(
            h,
            "<tr><td><b>{name}</b><small>{how}</small></td><td class=\"num\" data-l=\"Rating (95%)\">{rt}</td><td class=\"num\" data-l=\"Matches W-L-D\">{}</td><td class=\"num\" data-l=\"Rounds W-L-D\">{}</td><td class=\"num\" data-l=\"$ per side\">{}</td><td class=\"num\" data-l=\"Points per $\">{per}</td><td class=\"num\" data-l=\"Build\">{}</td><td class=\"num\" data-l=\"Adapt\">{adapt}</td><td data-l=\"Completed\">{} of {}{fails}</td><td data-l=\"Limits hit\">{}</td></tr>",
            wld(c.matches),
            wld(c.rounds),
            usd.map(money).unwrap_or("—".into()),
            rating(key, "build").map(|b| format!("{:.0}%", b * 100.0)).unwrap_or("—".into()),
            c.completed,
            c.played,
            html_escape(&limits),
            how = html_escape(&c.how),
            rt = match (r, lo, hi) {
                (Some(r), Some(lo), Some(hi)) if lo != hi => format!("{} <span class=\"t3\">({}–{})</span>", thousands(r), thousands(lo), thousands(hi)),
                (Some(r), _, _) => thousands(r),
                _ => "—".into(),
            },
        )
        .unwrap();
        if let (Some(r), Some(u)) = (r, usd) {
            if u > 0.0 {
                points.push((c.name.clone(), c.effort.clone(), r, lo.unwrap_or(r), hi.unwrap_or(r), u));
            }
        }
    }
    h.push_str("</tbody></table></div><p class=\"foot\">Rating: Bradley–Terry on the Elo scale over every round of every rated match; 0 is the house bot <i>still</i>. Points per $ = rating ÷ mean dollars per side. Adapt = round win rate in rounds 2–5 minus round 1, in points. Completed counts failed sides (refused, no-script, stalled, void) out of the averages; their labels are in brackets. The table is bb1 only.</p></section>");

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
        write!(
            h,
            "<li><a href=\"{page}\"><span class=\"who\"><span class=\"dot a\"></span>{a} <b class=\"num\">{} : {}</b> {b}<span class=\"dot b\"></span></span><span class=\"sub\"><span class=\"pips\">{pips}</span>{label} · {ended} · {id}</span></a></li>",
            p.score[0],
            p.score[1],
            page = html_escape(&p.page),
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
        Some(_) => "still = 0",
        None => "",
    };
    write!(s, "<text class=\"ax\" x=\"{}\" y=\"{:.1}\" text-anchor=\"end\">{zero_note}</text>", w - r - 4.0, py(0.0) - 6.0).unwrap();
    write!(s, "<text class=\"ax ttl\" x=\"{}\" y=\"{}\" text-anchor=\"middle\">Dollars per side (log scale)</text>", (l + w - r) / 2.0, hgt - 6.0).unwrap();
    // The front.
    let front: Vec<bool> = points
        .iter()
        .map(|p| !points.iter().any(|q| q.2 >= p.2 && q.5 <= p.5 && (q.2 > p.2 || q.5 < p.5)))
        .collect();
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
    s.push_str("</svg><figcaption><span class=\"key on\"></span>Nothing beats these on both axes <span class=\"key\"></span>Others · bars are the 95% intervals</figcaption></figure>");
    s
}

const USAGE: &str = "battlebench season [MATCH_DIR...] [--matches DIR] [--ratings FILE] [--title T] [--name FILE.html] [--out DIR]
    The season page (design 5.4, 5.8): the match folders given, else every match folder under DIR (default: the
    settings' \"matches\"). Ratings come from FILE (bb1-ratings/1); without it the rating columns are empty. Written
    to --out (default: the settings' \"views\") as FILE.html (default season.html).";

pub fn main(args: &[String]) -> Result<(), String> {
    let (mut dirs, mut matches, mut ratings, mut title, mut name, mut out) = (vec![], None, None, "bb1 · season".to_string(), "season.html".to_string(), None);
    let mut i = 0;
    while i < args.len() {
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
    let ratings = ratings.map(|p| read_json(&p)).transpose()?;
    let page = page(&dirs, ratings.as_ref(), &title)?;
    let out = crate::viewer::out_dir(out)?;
    let file = crate::viewer::write_page(&out, &name, &page)?;
    println!("{} ({} matches, {} KB)", file.display(), dirs.len(), page.len().div_ceil(1024));
    Ok(())
}
