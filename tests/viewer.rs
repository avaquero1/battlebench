//! The replay page and the season page (design 6, 5.4, 5.8), made from real match folders: a stand-in against a house
//! bot (all five rounds, breaks with notes and script changes) and a side that refuses (no rounds). The page must carry
//! everything itself (no request of any kind), stay under 1 MB, hold the record exactly, and go where the settings say.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use battlebench::viewer::{lines_changed, unpack};
use serde_json::Value;

mod common;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(args: &[&str], config: &Path) -> String {
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", config)
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// The two match folders, played once for every test here (one match at a time).
fn matches() -> &'static (PathBuf, PathBuf) {
    static M: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    M.get_or_init(|| {
        let base = repo().join("target/test-view");
        let _ = std::fs::remove_dir_all(&base);
        let config = repo().join("config.example.json");
        let a = base.join("matches/standin-vs-house");
        let b = base.join("matches/refused");
        run(&["match", "--a", "test/standin:ok", "--b", &format!("house:{}", common::top_bot()), "--deal", "test", "--id", "standin-vs-house", "--out", a.to_str().unwrap()], &config);
        run(&["match", "--a", "test/standin:refuse", "--b", "house:still", "--deal", "test", "--id", "refused", "--out", b.to_str().unwrap()], &config);
        (a, b)
    })
}

/// A settings file whose pages go to `views` and are linked into `links`.
fn settings(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = repo().join("target/test-view").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("config.example.json")).unwrap()).unwrap();
    v["views"] = dir.join("views").to_str().unwrap().into();
    v["view_links"] = dir.join("links").to_str().unwrap().into();
    let f = dir.join("settings.json");
    std::fs::write(&f, v.to_string()).unwrap();
    (f, dir.join("views"), dir.join("links"))
}

fn page_data(page: &str) -> Value {
    let start = page.find("<script type=\"application/json\" id=\"data\">").unwrap();
    let rest = &page[start..];
    let body = &rest[rest.find('>').unwrap() + 1..rest.find("</script>").unwrap()];
    serde_json::from_str(&body.replace("<\\/", "</")).unwrap()
}

#[test]
fn a_match_page_is_self_contained_small_and_where_the_settings_say() {
    let (a, b) = matches();
    let (config, views, links) = settings("pages");
    let out = run(&["view", a.to_str().unwrap(), b.to_str().unwrap()], &config);
    assert!(out.contains("standin-vs-house.html"), "{out}");
    let file = views.join("standin-vs-house.html");
    let page = std::fs::read_to_string(&file).unwrap();
    // Under 1 MB for a five-round match.
    assert!(page.len() < 1_000_000, "{} bytes", page.len());
    // Nothing is fetched: no link, image, frame or script source, no web address, and every url() is data.
    for bad in ["http://", "https://", "<link", "<img", "<iframe", " src=", "@import", "fetch(", "XMLHttpRequest", "WebSocket"] {
        assert!(!page.contains(bad), "the page holds {bad:?}");
    }
    for (i, _) in page.match_indices("url(") {
        assert!(page[i..].starts_with("url(data:"), "{}", &page[i..i + 40]);
    }
    // No machine path: not the match folder, not the home folder.
    assert!(!page.contains(a.to_str().unwrap()));
    if let Some(home) = std::env::var_os("HOME") {
        assert!(!page.contains(home.to_str().unwrap()));
    }
    // Geist is embedded, so its licence is beside the page, and the page is linked where the settings say.
    assert!(page.contains("font-family:Geist"));
    let ofl = std::fs::read_to_string(views.join("OFL.txt")).unwrap();
    assert!(ofl.contains("SIL OPEN FONT LICENSE") && ofl.contains("Geist"));
    assert_eq!(std::fs::read_link(links.join("standin-vs-house.html")).unwrap(), std::path::absolute(&file).unwrap());
    // A match with no rounds still has a page.
    let refused = page_data(&std::fs::read_to_string(views.join("refused.html")).unwrap());
    assert_eq!(refused["rounds"].as_array().unwrap().len(), 0);
    assert_eq!(refused["sides"][0]["label"], "refused");
}

#[test]
fn a_page_written_elsewhere_is_not_linked() {
    let (a, _) = matches();
    let (config, views, links) = settings("scratch");
    // The real page first: linked, as the settings say.
    run(&["view", a.to_str().unwrap()], &config);
    let real = std::path::absolute(views.join("standin-vs-house.html")).unwrap();
    let real_sheet = std::path::absolute(views.join("standin-vs-house-sheet.html")).unwrap();
    assert_eq!(std::fs::read_link(links.join("standin-vs-house.html")).unwrap(), real);
    assert_eq!(std::fs::read_link(links.join("standin-vs-house-sheet.html")).unwrap(), real_sheet);
    // A scratch copy (--out elsewhere) writes its pages there and leaves the links to the real ones alone.
    let scratch = views.parent().unwrap().join("scratch-out");
    let out = run(&["view", a.to_str().unwrap(), "--out", scratch.to_str().unwrap()], &config);
    assert!(out.contains("scratch-out/standin-vs-house.html"), "{out}");
    assert!(scratch.join("standin-vs-house.html").is_file() && scratch.join("standin-vs-house-sheet.html").is_file());
    assert_eq!(std::fs::read_link(links.join("standin-vs-house.html")).unwrap(), real);
    assert_eq!(std::fs::read_link(links.join("standin-vs-house-sheet.html")).unwrap(), real_sheet);
    assert_eq!(std::fs::read_link(links.join("OFL.txt")).unwrap(), std::path::absolute(views.join("OFL.txt")).unwrap());
    // The season page and the sheet command follow the same rule.
    run(&["season", a.to_str().unwrap(), "--out", scratch.to_str().unwrap(), "--name", "scratch-season.html"], &config);
    run(&["sheet", a.to_str().unwrap(), "--out", scratch.to_str().unwrap()], &config);
    assert!(scratch.join("scratch-season.html").is_file());
    assert!(!links.join("scratch-season.html").exists());
    assert_eq!(std::fs::read_link(links.join("standin-vs-house-sheet.html")).unwrap(), real_sheet);
    // --out naming the views folder itself (spelt another way) is the real place, so it links.
    std::fs::remove_file(links.join("standin-vs-house.html")).unwrap();
    let same = views.join("..").join("views");
    run(&["view", a.to_str().unwrap(), "--out", same.to_str().unwrap()], &config);
    assert_eq!(std::fs::canonicalize(links.join("standin-vs-house.html")).unwrap(), std::fs::canonicalize(&real).unwrap());
}

#[test]
fn the_page_holds_the_record_exactly() {
    let (a, _) = matches();
    let (page, d) = battlebench::viewer::match_page(a).unwrap();
    assert_eq!(page_data(&page), d);
    let result: Value = serde_json::from_str(&std::fs::read_to_string(a.join("result.json")).unwrap()).unwrap();
    let rounds = d["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 15, "an entry a battle: five rounds of three");
    for (i, r) in rounds.iter().enumerate() {
        let (k, b) = (i / 3, i % 3);
        assert_eq!((r["k"].as_u64(), r["b"].as_u64(), r["nb"].as_u64()), (Some(k as u64 + 1), Some(b as u64 + 1), Some(3)));
        let dir = a.join("rounds").join((k + 1).to_string()).join((b + 1).to_string());
        let csv = std::fs::read_to_string(dir.join("ticks.csv")).unwrap();
        // ticks.csv: tick,tank,x,y,hull,speed,turret,armour,reload,sees (west, then east, each tick).
        for (t, tank) in ["west", "east"].iter().enumerate() {
            let rows: Vec<Vec<&str>> = csv.lines().skip(1).map(|l| l.split(',').collect::<Vec<_>>()).filter(|c| c[1] == *tank).collect();
            assert_eq!(rows.len() as u64, r["n"].as_u64().unwrap());
            let sum = |key: &str, wrap: bool| -> Vec<i64> {
                let mut v = 0;
                unpack(r["tanks"][t][key].as_str().unwrap())
                    .into_iter()
                    .map(|d| {
                        v += d;
                        if wrap {
                            v = v.rem_euclid(3600);
                        }
                        v
                    })
                    .collect()
            };
            let milli = |s: &str| (s.parse::<f64>().unwrap() * 1000.0).round() as i64;
            let deci = |s: &str| (s.parse::<f64>().unwrap() * 10.0).round() as i64;
            assert_eq!(sum("x", false), rows.iter().map(|c| milli(c[2])).collect::<Vec<_>>());
            assert_eq!(sum("y", false), rows.iter().map(|c| milli(c[3])).collect::<Vec<_>>());
            assert_eq!(sum("h", true), rows.iter().map(|c| deci(c[4])).collect::<Vec<_>>());
            assert_eq!(sum("tu", true), rows.iter().map(|c| deci(c[6])).collect::<Vec<_>>());
            assert_eq!(sum("a", false), rows.iter().map(|c| c[7].parse::<i64>().unwrap()).collect::<Vec<_>>());
        }
        // Every shell, and the winner by side (A or B, not west or east).
        let shells = std::fs::read_to_string(dir.join("shells.csv")).unwrap().lines().count() - 1;
        assert_eq!(r["shells"].as_array().unwrap().len(), shells);
        let w = result["rounds"][k]["battles"][b]["winner"].as_str();
        assert_eq!(r["winner"].as_u64(), w.map(|w| if w == "A" { 0 } else { 1 }));
        let rw = result["rounds"][k]["winner"].as_str();
        assert_eq!(r["rw"].as_u64(), rw.map(|w| if w == "A" { 0 } else { 1 }), "the round's winner");
        // The marks the stand-in's script drew are all there.
        let marks = std::fs::read_to_string(dir.join("marks.csv")).unwrap().lines().count() - 1;
        let packed: usize = (0..2).map(|t| unpack(r["marks"][t]["t"].as_str().unwrap()).len()).sum();
        assert_eq!(packed, marks);
    }
    // What changed before each round: the build's size, then the lines changed and the side's own note.
    let c1 = &rounds[0]["changes"][0];
    assert!(c1["lines"].as_u64().unwrap() > 10, "{c1}");
    let c2 = &rounds[3]["changes"][0];
    assert!(c2["plus"].is_u64() && c2["minus"].is_u64(), "{c2}");
    assert!(c2["note"].as_str().unwrap().contains("Round 1"), "{c2}");
    assert!(rounds[3]["changes"][1].is_null(), "a house bot never changes");
    assert_eq!(d["sides"][1]["name"], common::top_bot());
    assert_eq!(d["sides"][0]["how"], "stand-in lane (no model)");
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_tree(&src, &dst);
        } else if e.file_type().unwrap().is_file() {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// The folder of the stand-in match as the runner leaves it after `played` rounds: no result.json, the log up to that
/// round's line, and none of the later rounds or breaks.
fn in_progress(name: &str, played: u32) -> PathBuf {
    let (a, _) = matches();
    let dir = repo().join("target/test-view").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_tree(a, &dir);
    for f in ["result.json", "summary.md"] {
        std::fs::remove_file(dir.join(f)).unwrap();
    }
    let log = std::fs::read_to_string(dir.join("runner.log")).unwrap();
    let next = played + 1;
    let cut = log.lines().position(|l| l.contains(&format!(" round {next} battle 1:")) || l.contains(&format!(" round {next}:"))).unwrap();
    std::fs::write(dir.join("runner.log"), log.lines().take(cut).collect::<Vec<_>>().join("\n") + "\n").unwrap();
    for k in played + 1..=5 {
        let _ = std::fs::remove_dir_all(dir.join("rounds").join(k.to_string()));
    }
    for slot in ["A", "B"] {
        for k in played.max(1)..5 {
            let _ = std::fs::remove_dir_all(dir.join("sides").join(slot).join("phases").join(format!("break-{k}")));
        }
        if played == 0 {
            let _ = std::fs::remove_dir_all(dir.join("sides").join(slot).join("phases"));
        }
    }
    dir
}

/// The page of a finished match, as it was before pages of matches in progress existed, for the stand-in against the
/// house bot `still` (seed 7, a fixed start and end time and one clock for each side). A change to the page itself
/// (viewer/*) changes this on purpose; then take the new hash from the failure message.
///
/// The page holds the script `still` played, which is `lib.js` followed by `lib-strong.js` where that file is present:
/// a copy of the code without it (the public one) has its own hash.
const FINISHED_PAGE_SHA256: &str = "8436e7cf777e8bba67e4107bff8a6420eccd5b672cd378a6168ae2b8b5b8c6d4";
const FINISHED_PAGE_SHA256_WITHOUT_LIB_STRONG: &str = "30795f6a95e399a72fbf8a96166ec43d68fcda32545aeffb8564845db851df05";

#[test]
fn the_page_of_a_finished_match_is_as_it_was() {
    use sha2::{Digest, Sha256};
    let dir = repo().join("target/test-view-fixed/finished-fixed");
    let _ = std::fs::remove_dir_all(&dir);
    run(&["match", "--a", "test/standin:ok", "--b", "house:still", "--deal", "test", "--id", "golden", "--seed", "7", "--out", dir.to_str().unwrap()], &repo().join("config.example.json"));
    let edit = |file: &str, f: &dyn Fn(&mut Value)| {
        let path = dir.join(file);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        f(&mut v);
        std::fs::write(&path, v.to_string()).unwrap();
    };
    // what the match ran on is the machine's (an image or the host's /usr, caps or none): fixed here
    let ran_on = serde_json::json!({"words": "workbench image 0123456789abcdef · tsc · arena caps systemd (400% CPU, 4G memory, 4 threads)"});
    edit("match.json", &|m| {
        m["created"] = "2026-01-01T00:00:00Z".into();
        m["environment"] = ran_on.clone();
    });
    edit("result.json", &|r| {
        r["environment"] = ran_on.clone();
        r["ended"] = "2026-01-01T01:00:00Z".into();
        for slot in ["A", "B"] {
            r["sides"][slot]["time_s"] = 1.0.into();
        }
    });
    let (page, d) = battlebench::viewer::match_page(&dir).unwrap();
    assert!(d.get("live").is_none() && !page.contains("latest record"), "a finished match's page is not a live page");
    let sha: String = Sha256::digest(page.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    let want = if battlebench::house::source("still").unwrap().contains("function dodge(") { FINISHED_PAGE_SHA256 } else { FINISHED_PAGE_SHA256_WITHOUT_LIB_STRONG };
    assert_eq!(sha, want, "the page of a finished match changed");
}

fn append_log(dir: &Path, line: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("runner.log")).unwrap();
    writeln!(f, "{line}").unwrap();
}

#[test]
fn a_match_in_progress_has_a_page_with_the_rounds_played_and_no_final_score() {
    let (a, _) = matches();
    let dir = in_progress("live-2", 2);
    let before = std::fs::read_to_string(dir.join("runner.log")).unwrap();
    let (page, d) = battlebench::viewer::match_page(&dir).unwrap();
    // The record is read, not written.
    assert_eq!(before, std::fs::read_to_string(dir.join("runner.log")).unwrap());
    assert!(!dir.join("result.json").exists());
    assert_eq!(page_data(&page), d);
    let live = &d["live"];
    assert_eq!((live["played"].as_u64(), live["of"].as_u64()), (Some(2), Some(5)));
    assert!(live["paused"].is_null() && live["last"].as_str().unwrap().ends_with('Z'), "{live}");
    assert!(d["label"].is_null() && d["winner"].is_null() && d["ended"].is_null());
    assert!(page.contains("In progress: round 2 of 5 played"));
    assert!(page.contains("latest record ${L.last}"));
    // Each round played is what the finished match's page shows for it, and the score is what those rounds make.
    let (_, done) = battlebench::viewer::match_page(a).unwrap();
    assert_eq!(d["rounds"].as_array().unwrap().len(), 6, "two rounds of three battles");
    for i in 0..6 {
        assert_eq!(d["rounds"][i], done["rounds"][i], "entry {i}");
    }
    let won = |who: u64| done["rounds"].as_array().unwrap()[..6].iter().filter(|r| r["b"] == 3 && r["rw"].as_u64() == Some(who)).count() as i64;
    assert_eq!(d["score"], serde_json::json!([won(0), won(1)]));
    assert_eq!(d["sides"][0]["name"], done["sides"][0]["name"]);
    assert_eq!(d["sides"][1]["label"], "house");
    // A model side's money and time are the sum of its finished phases.
    let paid: f64 = ["build", "break-1"].iter().map(|p| {
        let row: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("sides/A/phases").join(p).join("phase.json")).unwrap()).unwrap();
        row["ledger"]["usd"].as_f64().unwrap()
    }).sum();
    assert!((d["sides"][0]["usd"].as_f64().unwrap() - paid).abs() < 1e-3, "{} against {paid}", d["sides"][0]["usd"]);
}

#[test]
fn a_page_of_a_held_match_says_paused_and_why() {
    let dir = in_progress("live-held", 1);
    append_log(&dir, "2026-12-17T08:00:00Z hold (the plan window has 8% left): the match waits, both clocks stopped");
    append_log(&dir, "2026-12-17T08:01:00Z held: the plan window has 8% left, back at 50% (asking again in 60.0 s)");
    let (page, d) = battlebench::viewer::match_page(&dir).unwrap();
    assert_eq!(d["live"]["played"], 1);
    assert_eq!(d["live"]["paused"]["since"], "2026-12-17T08:00:00Z");
    assert_eq!(d["live"]["paused"]["why"], "the plan window has 8% left, back at 50%");
    assert_eq!(d["live"]["last"], "2026-12-17T08:01:00Z");
    assert!(page.contains("In progress: round 1 of 5 played · paused since 2026-12-17T08:00:00Z: the plan window has 8% left, back at 50%"));
    // Once the hold is over the page says nothing of it.
    append_log(&dir, "2026-12-17T09:00:00Z hold over after 1 h: the match goes on");
    let (page, d) = battlebench::viewer::match_page(&dir).unwrap();
    assert!(d["live"]["paused"].is_null() && !page.contains("paused since"));
    // A pause of a side (a provider's limit) counts too, until the sides resume.
    append_log(&dir, "2026-12-17T09:10:00Z side A break-1: pause (provider usage limit)");
    assert_eq!(battlebench::viewer::match_page(&dir).unwrap().1["live"]["paused"]["why"], "provider usage limit");
    append_log(&dir, "2026-12-17T09:11:00Z side A break-1: resumed after a pause (provider usage limit, 60.0 s)");
    assert!(battlebench::viewer::match_page(&dir).unwrap().1["live"]["paused"].is_null());
}

#[test]
fn a_match_with_no_round_played_yet_still_has_a_page() {
    let dir = in_progress("live-0", 0);
    let (page, d) = battlebench::viewer::match_page(&dir).unwrap();
    assert_eq!(d["rounds"].as_array().unwrap().len(), 0);
    assert_eq!(d["live"]["played"], 0);
    assert!(page.contains("In progress: no round of 5 played yet"));
    // A folder with no log and no result is no match being played: the error is still about result.json.
    let none = repo().join("target/test-view/live-none");
    let _ = std::fs::remove_dir_all(&none);
    std::fs::create_dir_all(&none).unwrap();
    std::fs::copy(dir.join("match.json"), none.join("match.json")).unwrap();
    assert!(battlebench::viewer::match_page(&none).unwrap_err().contains("result.json"));
}

#[test]
fn the_season_page_lists_the_matches_with_the_table_and_the_chart() {
    let (a, b) = matches();
    let (config, views, _) = settings("season");
    // The page links a match's replay page once `view` has made it.
    run(&["view", a.to_str().unwrap(), b.to_str().unwrap()], &config);
    run(&["season", a.to_str().unwrap(), b.to_str().unwrap(), "--ratings", repo().join("viewer/example-ratings.json").to_str().unwrap(), "--title", "bb1 · test"], &config);
    let page = std::fs::read_to_string(views.join("season.html")).unwrap();
    assert!(page.starts_with(&format!("<!doctype html>\n<!-- {} -->\n", battlebench::record::CANARY)), "the season page carries the canary");
    for want in ["standin-vs-house.html", "refused.html", "Rating (interval)", "Points per $", "made-up numbers", "<svg", "class=\"pt on\"", "0 of 1 <span class=\"t3\">(refused)", "bb1 · test"] {
        assert!(page.contains(want), "the season page has no {want:?}");
    }
    for bad in ["http://", "https://", "<script", "<link", "<img"] {
        assert!(!page.contains(bad), "the season page holds {bad:?}");
    }
    // stand-in ok: $0.20 a side (its test price), made-up rating 310 -> 1,550 points per dollar.
    assert!(page.contains("$0.20") && page.contains("1,550"), "points per dollar");
    // Without ratings the rating columns are empty and there is no chart.
    run(&["season", a.to_str().unwrap(), "--name", "bare.html"], &config);
    let bare = std::fs::read_to_string(views.join("bare.html")).unwrap();
    assert!(bare.contains("No ratings file") && !bare.contains("<svg"));
}

#[test]
fn lines_changed_counts_like_a_diff() {
    assert_eq!(lines_changed("a\nb\nc\nd\n", "a\nc\nd\ne\nf\n"), (2, 1));
    assert_eq!(lines_changed("x\n", "y\n"), (1, 1));
}

#[test]
fn a_live_page_counts_a_retrys_money_once_and_says_the_check_failed_twice() {
    let dir = in_progress("live-retry", 2);
    let phases = dir.join("sides/A/phases");
    let main_path = phases.join("break-1/phase.json");
    let mut main: Value = serde_json::from_str(&std::fs::read_to_string(&main_path).unwrap()).unwrap();
    main["check"]["ok"] = false.into();
    std::fs::write(&main_path, main.to_string()).unwrap();
    // the retry's row holds the phase's money so far, the main turn's included
    let mut retry = main.clone();
    retry["turn"] = "retry".into();
    retry["ledger"]["usd"] = (main["ledger"]["usd"].as_f64().unwrap() + 0.05).into();
    std::fs::create_dir_all(phases.join("break-1-retry")).unwrap();
    std::fs::write(phases.join("break-1-retry/phase.json"), retry.to_string()).unwrap();
    let (_, d) = battlebench::viewer::match_page(&dir).unwrap();
    let build: Value = serde_json::from_str(&std::fs::read_to_string(phases.join("build/phase.json")).unwrap()).unwrap();
    let paid = build["ledger"]["usd"].as_f64().unwrap() + retry["ledger"]["usd"].as_f64().unwrap();
    assert!((d["sides"][0]["usd"].as_f64().unwrap() - paid).abs() < 1e-3, "{} against {paid}", d["sides"][0]["usd"]);
    let flags = d["sides"][0]["flags"].to_string();
    assert!(flags.contains("break-1: kept the previous script (the hand-in failed the check twice)"), "{flags}");
}

/// What the page's scripts after viewer.js leave in the headline, given the text viewer.js drew there: they run in node
/// against a stub of the three things they touch (the data, the headline, a MutationObserver that never fires).
/// Returns None when node is not here.
fn headline_after_the_page_scripts(page: &str, drawn: &str) -> Option<String> {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("no node: the headline check is skipped");
        return None;
    }
    let mut scripts: Vec<&str> = vec![];
    let mut rest = page;
    while let Some(at) = rest.find("<script") {
        let open = at + rest[at..].find('>').unwrap() + 1;
        let close = open + rest[open..].find("</script>").unwrap();
        if !rest[at..open].contains("application/json") {
            scripts.push(&rest[open..close]);
        }
        rest = &rest[close..];
    }
    // the first is viewer.js, which drew `drawn`; the rest run after it
    let data = {
        let start = page.find("<script type=\"application/json\" id=\"data\">").unwrap();
        let body = &page[start..];
        body[body.find('>').unwrap() + 1..body.find("</script>").unwrap()].replace("<\\/", "</")
    };
    let harness = format!(
        "const data = {{ textContent: {} }}; const head = {{ textContent: {} }};\n\
         globalThis.document = {{ getElementById: (id) => (id === 'data' ? data : id === 'headline' ? head : null), querySelector: () => null, querySelectorAll: () => [], body: {{ insertBefore() {{}} }}, createElement: () => ({{ setAttribute() {{}}, style: {{}}, appendChild() {{}} }}) }};\n\
         globalThis.MutationObserver = class {{ observe() {{}} }};\n",
        serde_json::to_string(&data).unwrap(),
        serde_json::to_string(drawn).unwrap()
    );
    let mut js = harness;
    for s in scripts.iter().skip(1) {
        js += &format!("(function(){{\n{s}\n}})();\n");
    }
    js += "console.log(head.textContent);\n";
    let f = repo().join("target/test-view/headline.js");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, js).unwrap();
    let o = Command::new("node").arg(&f).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

#[test]
fn the_headline_of_a_stopped_or_void_match_does_not_say_drawn() {
    // viewer.js draws "A drawn match, a–b" for every match with no winner, and a void match has none: a stopped match
    // that stood 1–0 read "A drawn match, 1–0" under its "Stopped" card. A match that really ended level keeps it.
    let (a, _) = matches();
    let case = |name: &str, edit: &dyn Fn(&mut Value)| {
        let dir = repo().join("target/test-view").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        copy_tree(a, &dir);
        let path = dir.join("result.json");
        let mut r: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        edit(&mut r);
        std::fs::write(&path, r.to_string()).unwrap();
        let (page, d) = battlebench::viewer::match_page(&dir).unwrap();
        (page, d)
    };
    let two_rounds = |r: &mut Value| {
        let kept: Vec<Value> = r["rounds"].as_array().unwrap().iter().take(2).cloned().collect();
        r["rounds"] = Value::Array(kept);
        r["score"] = serde_json::json!({"A": 1, "B": 0});
    };
    let stopped = serde_json::json!({"signal": "SIGTERM", "at": "2026-12-19T10:00:00Z", "phase": "break-2", "sides": {"A": "cut", "B": "house bot"}});
    let drawn = "A drawn match, 1–0";

    let (page, d) = case("headline-stopped", &|r| {
        two_rounds(r);
        r["label"] = "void".into();
        r["winner"] = Value::Null;
        r["stopped"] = stopped.clone();
    });
    assert_eq!((d["label"].as_str(), d["winner"].is_null(), d["stopped"].is_object()), (Some("void"), true, true));
    if let Some(h) = headline_after_the_page_scripts(&page, drawn) {
        assert_eq!(h, "Stopped at 1–0");
    }

    let (page, _) = case("headline-void", &|r| {
        two_rounds(r);
        r["label"] = "void".into();
        r["winner"] = Value::Null;
    });
    if let Some(h) = headline_after_the_page_scripts(&page, drawn) {
        assert_eq!(h, "Void at 1–0");
    }

    // a match that was played to the end and ended level, and a rated win, are as they were
    let (page, _) = case("headline-level", &|r| {
        r["label"] = "rated".into();
        r["winner"] = "draw".into();
    });
    if let Some(h) = headline_after_the_page_scripts(&page, "A drawn match, 0–0") {
        assert_eq!(h, "A drawn match, 0–0");
    }
}
