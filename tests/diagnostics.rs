//! Design 5.7's diagnostics on stand-in matches (no model): the gauntlet plays every script version a side hands in,
//! and a script it has played (by SHA-256) is not played again; Grounded from the stand-in's tool log; Running from
//! the rounds' orders.csv; Size from the scripts and the ledgers. The season report and page show them beside the
//! rating, never in the table of 5.8. At most 3 battles at once, one match at a time.
use std::path::{Path, PathBuf};
use std::process::Command;

use battlebench::diag;
use serde_json::{json, Value};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(args: &[&str]) -> String {
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", repo().join("config.example.json"))
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

/// The text between a heading and the next heading of the same level or higher.
fn section<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let a = text.find(start).unwrap_or_else(|| panic!("no {start:?}"));
    let rest = &text[a..];
    &rest[..rest[start.len()..].find(end).map_or(rest.len(), |b| b + start.len())]
}

#[test]
fn the_diagnostics_of_stand_in_matches_sit_beside_the_rating() {
    let dir = repo().join("target/test-diagnostics");
    let _ = std::fs::remove_dir_all(&dir);
    let matches = dir.join("matches");
    // mixed: the example, a comment after reading the record (no battle after), back to the example, unchanged, a
    // comment before reading the record (a battle after). faulty: two errors, a soft stop and a restart each round.
    for id in ["mixed", "faulty"] {
        run(&["match", "--a", &format!("test/standin:{id}"), "--b", "house:still", "--deal", "test", "--id", id, "--out", matches.join(id).to_str().unwrap()]);
    }
    let example = std::fs::read_to_string(repo().join("pack/example/tank.js")).unwrap().lines().count() as u32;

    // The library, one match at a time.
    let [(_, mixed), (still, none)] = diag::match_sides(&matches.join("mixed")).unwrap();
    assert!(none.is_none(), "a house side has no Grounded or Size");
    // running counts both: five rounds of three battles
    assert_eq!((still.rounds, still.battles, still.errors, still.soft_stops, still.restarts), (5, 15, 0, 0, 0));
    let m = mixed.unwrap();
    assert!(m.logged());
    let per: Vec<(&str, Option<bool>, Option<bool>)> = m.phases.iter().map(|p| (p.phase.as_str(), p.read_first, p.tested)).collect();
    assert_eq!(
        per,
        [("build", None, Some(true)), ("break-1", Some(true), Some(false)), ("break-2", Some(true), Some(true)), ("break-3", None, None), ("break-4", Some(false), Some(true))],
        "{m:#?}"
    );
    assert_eq!((m.read_first(), m.tested(), m.unseen), ([2, 3], [3, 4], 0));
    assert_eq!(m.lines, [example, example + 1, example, example + 1], "four versions played; break-3 changed nothing");
    assert_eq!(m.changed, [1, 1, 0, 1]);
    assert_eq!(m.context, ["build", "break-1", "break-2", "break-3", "break-4"].map(|p| (p.to_string(), Some(2000))), "the stand-in's made-up requests");

    let [(f, _), _] = diag::match_sides(&matches.join("faulty")).unwrap();
    let res = json(&matches.join("faulty/result.json"));
    assert!(res["rounds"].as_array().unwrap().iter().all(|r| r["ticks"].as_u64().unwrap() > 360), "every round outlives the planned faults");
    // each battle of a round plays the same planned faults: five rounds of three battles
    assert_eq!((f.rounds, f.battles, f.errors, f.soft_stops, f.restarts, f.dead_battles, f.dead_rounds), (5, 15, 30, 15, 15, 0, 0));
    let (median, largest) = f.ops_median_max().unwrap();
    assert!(median < 1_000_000 && largest >= 150_000_000, "the hard stop's tick is the largest: {median} {largest}");

    // The report: every version plays the gauntlet, and the example (handed in for rounds 1 and 3) only once.
    let set = dir.join("gauntlet.json");
    std::fs::write(&set, "{\"format\":\"bb1-mapset/1\",\"name\":\"gauntlet\",\"maps\":[8000]}\n").unwrap();
    let out = dir.join("views");
    let args = ["report", "--matches", matches.to_str().unwrap(), "--out", out.to_str().unwrap(), "--gauntlet", set.to_str().unwrap(), "--resamples", "100", "--title", "bb1 · diagnostics"];
    let said = run(&args);
    assert!(said.contains("gauntlet: 1 maps; 5 script versions, 4 played now"), "{said}");
    let kept = std::fs::read_to_string(out.join("season-gauntlet.jsonl")).unwrap();
    assert_eq!(kept.lines().count(), 4, "one line per distinct script");
    let again = run(&args);
    assert!(again.contains("5 script versions, 0 played now"), "{again}");

    let r = json(&out.join("season-ratings.json"));
    let mc = &r["cells"]["test/standin:mixed"];
    let v: Vec<f64> = mc["gauntlet_versions"][0].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    assert_eq!(v.len(), 4);
    assert_eq!(v[0], v[2], "the same script, the same score");
    assert_eq!(mc["build"].as_f64(), Some(v[0]));
    assert!((mc["general"].as_f64().unwrap() - (v[3] - v[0])).abs() < 1e-3);
    assert_eq!(mc["diagnostics"]["grounded"], json!({"logged": true, "read_first": [2, 3], "battled_after_last_edit": [3, 4], "unseen": 0}));
    assert_eq!(mc["diagnostics"]["size"][0]["changed"], json!([1, 1, 0, 1]));
    let fr = &r["cells"]["test/standin:faulty"]["diagnostics"]["running"];
    assert_eq!((fr["rounds"].as_u64(), fr["battles"].as_u64()), (Some(5), Some(15)));
    // two errors, a soft stop and a restart a battle; a round is three battles, so three times that
    assert_eq!((fr["errors_a_battle"].as_f64(), fr["soft_stops_a_battle"].as_f64(), fr["restarts_a_battle"].as_f64()), (Some(2.0), Some(1.0), Some(1.0)));
    assert_eq!((fr["errors_a_round"].as_f64(), fr["soft_stops_a_round"].as_f64(), fr["restarts_a_round"].as_f64()), (Some(6.0), Some(3.0), Some(3.0)));
    assert_eq!((fr["dead_battles"].as_u64(), fr["dead_rounds"].as_u64()), (Some(0), Some(0)));
    assert!(r["cells"]["house:still"]["diagnostics"].get("grounded").is_none());

    // The Markdown: the diagnostics beside the rating, and none of them inside the table of 5.8.
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    let table = section(&md, "## The table (design 5.8)", "\n## ");
    for word in ["Grounded", "Read the record", "Gauntlet by version", "soft stops", "Lines", "Context"] {
        assert!(!table.contains(word), "the table of 5.8 holds {word:?}:\n{table}");
    }
    let how = section(&md, "### How it worked", "### Size");
    let size = section(&md, "### Size", "\n## ");
    let row = |t: &str, name: &str| t.lines().find(|l| l.starts_with(&format!("| {name} |"))).unwrap_or_else(|| panic!("no row {name}:\n{t}")).to_string();
    let rating = format!("{}", mc["rating"].as_f64().unwrap().round() as i64);
    let mixed_row = row(how, "stand-in mixed");
    assert!(mixed_row.starts_with(&format!("| stand-in mixed | {rating} | 2 of 3 breaks | 3 of 4 phases | 0.0 · 0.0 · 0.0 | ")), "the rating beside: {mixed_row}");
    assert_eq!(row(size, "stand-in mixed"), format!("| stand-in mixed | {rating} | {example} → {} → {example} → {} | 1 · 1 · 0 · 1 | 2.0 k · 2.0 k · 2.0 k · 2.0 k · 2.0 k |", example + 1, example + 1));
    assert!(how.contains("restarts a battle | Errors · soft stops · restarts a round |"), "both are labelled:\n{how}");
    assert!(row(how, "stand-in faulty").contains("| no edit seen | 1 of 1 phases | 2.0 · 1.0 · 1.0 | 6.0 · 3.0 · 3.0 |"), "{}", row(how, "stand-in faulty"));
    assert!(row(how, "still").contains("| — | — | 0.0 · 0.0 · 0.0 | 0.0 · 0.0 · 0.0 |"), "{}", row(how, "still"));
    assert!(row(size, "still").ends_with("| — | — | — |"), "{}", row(size, "still"));
    let scripts = section(&md, "### The scripts", "### How");
    assert!(scripts.lines().any(|l| l.starts_with("| stand-in mixed |") && l.matches('%').count() >= 5), "{scripts}");

    // The page: the same, in its own section after the table.
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    let t = section(&page, "<h2 class=\"cap\">The table</h2>", "</section>");
    for word in ["Read the record", "Gauntlet by version", "soft stops", "Context"] {
        assert!(!t.contains(word), "the page's table holds {word:?}");
    }
    let d = section(&page, "<h2 class=\"cap\">Diagnostics</h2>", "</section>");
    for want in ["How it worked", "Size", "Gauntlet by version", "2 of 3 breaks", "3 of 4 phases", "2.0 · 1.0 · 1.0", "6.0 · 3.0 · 3.0", "restarts a round", "1 · 1 · 0 · 1", "data-l=\"Read the record first\""] {
        assert!(d.contains(want), "the page's diagnostics have no {want:?}");
    }
    assert!(page.find("The table").unwrap() < page.find("How it worked").unwrap());
}
