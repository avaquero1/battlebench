//! What a report may combine and what it claims: matches of different experiments are refused or split; a retry's money
//! counts once; an interval says what it rests on; cells that never met are named. The match folders are written by hand
//! (no battles), so these tests are quick.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use battlebench::season;
use serde_json::{json, Value};

fn base(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-report-stats").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn house(bot: &str) -> Value {
    json!({"kind": "house", "bot": bot})
}

fn model(m: &str) -> Value {
    json!({"kind": "lane", "lane": "api-key/claude", "model": m, "effort": "high"})
}

/// A rated match folder: deal, pack, the sides' specs, each round's winner ("A", "B"), and phase rows for side A.
fn fake_match(dir: &Path, id: &str, deal: &str, test: bool, pack: &str, specs: [Value; 2], winners: &[&str], phases: Vec<Value>) -> PathBuf {
    let d = dir.join(id);
    std::fs::create_dir_all(&d).unwrap();
    let mut deal_json = json!({"name": deal});
    if test {
        deal_json["test"] = json!(true);
    }
    let m = json!({"id": id, "deal": deal_json, "versions": {"pack": pack}, "sides": {"A": specs[0], "B": specs[1]}});
    std::fs::write(d.join("match.json"), m.to_string()).unwrap();
    let rounds: Vec<Value> = winners.iter().enumerate().map(|(i, w)| json!({"round": i + 1, "winner": w})).collect();
    let (a, b) = (winners.iter().filter(|w| **w == "A").count(), winners.iter().filter(|w| **w == "B").count());
    let side = |spec: &Value, phases: Vec<Value>| {
        let house = spec["kind"] == "house";
        json!({"spec": spec, "label": if house { "house" } else { "completed" }, "usd": 1.0, "flags": [], "phases": phases, "scripts": []})
    };
    let r = json!({
        "id": id, "label": "rated", "score": {"A": a, "B": b}, "winner": if a > b { "A" } else if b > a { "B" } else { "draw" },
        "rounds": rounds, "ended": "2026-12-17T10:00:00Z", "sides": {"A": side(&specs[0], phases), "B": side(&specs[1], vec![])},
    });
    std::fs::write(d.join("result.json"), r.to_string()).unwrap();
    d
}

fn bb(args: &[&str]) -> Output {
    Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config.example.json"))
        .env_remove("BB_HOOK")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn report(dirs: &[&PathBuf], out: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["report"];
    let names: Vec<String> = dirs.iter().map(|d| d.to_str().unwrap().to_string()).collect();
    args.extend(names.iter().map(String::as_str));
    args.extend(["--out", out.to_str().unwrap(), "--gauntlet", "none", "--resamples", "100"]);
    args.extend(extra);
    bb(&args)
}

/// Two real deals (bb1 and smoke) with the same pack, and a test-deal match.
fn three_experiments(name: &str) -> (PathBuf, Vec<PathBuf>) {
    let dir = base(name);
    let m = dir.join("matches");
    let one = fake_match(&m, "bb1-a", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "B"], vec![]);
    let two = fake_match(&m, "smoke-a", "smoke", false, "p1", [model("claude-y"), house("still")], &["B", "B", "A"], vec![]);
    let three = fake_match(&m, "test-a", "test", true, "p1", [model("claude-x"), house("still")], &["A", "A", "A"], vec![]);
    (dir, vec![one, two, three])
}

#[test]
fn a_report_refuses_matches_of_different_experiments() {
    let (dir, ms) = three_experiments("refuse");
    let out = dir.join("out");
    let o = report(&[&ms[0], &ms[1]], &out, &[]);
    assert!(!o.status.success(), "{}", text(&o));
    let said = text(&o);
    assert!(said.contains("2 different experiments") && said.contains("bb1/p1 (1 match)") && said.contains("smoke/p1 (1 match)"), "{said}");
    assert!(said.contains("--experiment") && said.contains("--mixed"), "{said}");
    assert!(!out.join("season-ratings.json").exists(), "a refused report wrote nothing");
    // The ladder and the season page choose the same way.
    let o = bb(&["ladder", ms[0].to_str().unwrap(), ms[1].to_str().unwrap()]);
    assert!(!o.status.success() && text(&o).contains("different experiments"), "{}", text(&o));
    let o = bb(&["season", ms[0].to_str().unwrap(), ms[1].to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert!(!o.status.success() && text(&o).contains("different experiments"), "{}", text(&o));
}

#[test]
fn a_report_can_name_one_experiment_or_say_it_mixes() {
    let (dir, ms) = three_experiments("split");
    let all: Vec<&PathBuf> = ms.iter().collect();

    // --experiment picks one by the deal's name: only its matches are rated, the others are named as left out.
    let out = dir.join("one");
    let o = report(&all, &out, &["--experiment", "smoke"]);
    assert!(o.status.success(), "{}", text(&o));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("season-ratings.json")).unwrap()).unwrap();
    assert_eq!((r["matches"].as_u64(), r["mixed"].as_bool()), (Some(1), Some(false)));
    assert_eq!(r["experiments"], json!({"smoke/p1": 1}));
    assert_eq!(r["left_out"].as_array().map(Vec::len), Some(2), "{r}");
    assert!(r["cells"].get("api-key/claude:claude-x:high").is_none(), "the other experiment's cell is not here: {r}");
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    assert!(md.contains("Experiment smoke/p1: 1 match.") && md.contains("Left out of the ratings: bb1-a"), "{md}");
    assert!(!md.contains("| X · high") && !md.contains("- test-a (rated"), "{md}");

    // Without a choice a test deal drops out when real matches are there; two real experiments still refuse.
    let o = report(&[&ms[0], &ms[2]], &dir.join("real-and-test"), &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("left out test-a: test deal"), "{}", text(&o));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("real-and-test/season-ratings.json")).unwrap()).unwrap();
    assert_eq!(r["matches"].as_u64(), Some(1));
    // Matches of the test deal alone are one experiment and report as they did.
    let o = report(&[&ms[2]], &dir.join("test-only"), &[]);
    assert!(o.status.success() && !text(&o).contains("left out"), "{}", text(&o));

    // --mixed combines them and says so everywhere.
    let out = dir.join("mixed");
    let o = report(&[&ms[0], &ms[1]], &out, &["--mixed"]);
    assert!(o.status.success(), "{}", text(&o));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("season-ratings.json")).unwrap()).unwrap();
    assert_eq!(r["mixed"].as_bool(), Some(true));
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    assert!(md.contains("**Warning.** Mixed experiments: bb1/p1 (1), smoke/p1 (1)."), "{md}");
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("Mixed experiments: bb1/p1 (1), smoke/p1 (1)."), "the page says it too");

    // An experiment nobody played is an error that lists what there is.
    let o = report(&all, &dir.join("none"), &["--experiment", "nothing"]);
    assert!(!o.status.success() && text(&o).contains("no match belongs to the experiment nothing"), "{}", text(&o));
}

#[test]
fn a_retry_is_counted_once_in_the_phase_averages() {
    let dir = base("retry");
    let phases = vec![
        json!({"phase": "build", "turn": "main", "time_s": 10.0, "ledger": {"usd": 0.04}}),
        // The retry shares the build's ledger: 0.08 is the build's total, the main turn's 0.04 included.
        json!({"phase": "build", "turn": "retry", "time_s": 6.0, "ledger": {"usd": 0.08}}),
        json!({"phase": "break-1", "turn": "main", "time_s": 20.0, "ledger": {"usd": 0.50}}),
        json!({"phase": "break-2", "turn": "main", "time_s": 30.0, "ledger": {"usd": 0.10}}),
        json!({"phase": "break-2", "turn": "retry", "time_s": 10.0, "ledger": {"usd": 0.30}}),
    ];
    let m = fake_match(&dir, "m1", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "B", "A"], phases);
    let (cells, _) = season::count(&[m]).unwrap();
    let c = &cells["api-key/claude:claude-x:high"];
    assert_eq!(c.build_usd, vec![0.08], "one build, its total");
    assert_eq!(c.build_s, vec![16.0], "the build's two turns, added");
    assert_eq!(c.break_usd, vec![0.50, 0.30], "two breaks; break-2's total is its last row");
    assert_eq!(c.break_s, vec![20.0, 40.0]);
}

#[test]
fn the_report_says_what_the_numbers_rest_on() {
    let dir = base("claims");
    let m = dir.join("matches");
    // still and wander; claude-x won both of its matches against still (two matches, one outcome); claude-y played
    // wander once, and a third pair (claude-z and claude-w) never met anyone else.
    let a = fake_match(&m, "x1", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "A"], vec![]);
    let b = fake_match(&m, "x2", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "A"], vec![]);
    let c = fake_match(&m, "y1", "bb1", false, "p1", [model("claude-y"), house("still")], &["A", "B", "A"], vec![]);
    let out = dir.join("out");
    let o = report(&[&a, &b, &c], &out, &[]);
    assert!(o.status.success(), "{}", text(&o));
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    // The cell with two matches shows how many its interval rests on; the cell with one shows no interval.
    assert!(md.contains("| X · high | ") && md.contains("; 2 matches)"), "{md}");
    assert!(md.contains("| Y · high | ") && md.contains("(one match: no interval)"), "{md}");
    assert!(md.contains("A rule of thumb for reading the table, not a test of significance."), "{md}");
    assert!(md.contains("The 95% is the aim, not a promise") && md.contains("44%, 86%, 89%, 93% and 95%"), "{md}");
    assert!(md.contains("Points per $ (above still)"), "{md}");

    // No house bot: the scale's zero is the prior's centre and groups that never met cannot be compared.
    let m = dir.join("apart");
    let p = fake_match(&m, "p1", "bb1", false, "p1", [model("claude-x"), model("claude-y")], &["A", "B", "A"], vec![]);
    let q = fake_match(&m, "q1", "bb1", false, "p1", [model("claude-z"), model("claude-w")], &["A", "A", "B"], vec![]);
    let out = dir.join("apart-out");
    let o = report(&[&p, &q], &out, &[]);
    assert!(o.status.success(), "{}", text(&o));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("season-ratings.json")).unwrap()).unwrap();
    assert_eq!(r["zero"].as_str(), Some("mean"));
    assert_eq!(r["apart"].as_array().map(Vec::len), Some(2), "{r}");
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    assert!(md.contains("no house bot is in these matches") && md.contains("Cells that never met, even through other cells:"), "{md}");
    assert!(md.contains("Their ratings cannot be compared with each other."), "{md}");
    // Points per dollar has no meaning here: no cell has a value in it.
    let per: Vec<&str> = md.lines().skip_while(|l| !l.starts_with("## Raw and per dollar")).skip(4).take_while(|l| l.starts_with('|')).collect();
    assert!(per.is_empty(), "{per:?}");
}

#[test]
fn the_season_page_links_only_the_replay_pages_that_exist() {
    let dir = base("links");
    let m = fake_match(&dir.join("matches"), "link-1", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "A"], vec![]);
    let out = dir.join("out");
    let o = bb(&["season", m.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("no replay page yet (battlebench view)") && !page.contains("href=\"link-1.html\""), "{page}");
    std::fs::write(out.join("link-1.html"), "x").unwrap();
    let o = bb(&["season", m.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("href=\"link-1.html\"") && !page.contains("no replay page yet"), "{page}");
}
