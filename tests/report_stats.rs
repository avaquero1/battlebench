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
    assert!(said.contains("2 different experiments") && said.contains(&format!("{} (1 match)", key_of(&ms[0]))) && said.contains(&format!("{} (1 match)", key_of(&ms[1]))), "{said}");
    assert!(said.contains("bb1/p1/") && said.contains("smoke/p1/"), "the key is the deal, the pack and a hash of the deal: {said}");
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
    assert_eq!(r["experiments"], json!({ key_of(&ms[1]): 1 }));
    assert_eq!(r["left_out"].as_array().map(Vec::len), Some(2), "{r}");
    assert!(r["cells"].get("claude-code:claude-x:high").is_none(), "the other experiment's cell is not here: {r}");
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    assert!(md.contains(&format!("Experiment {}: 1 match.", key_of(&ms[1]))) && md.contains("Left out of the ratings: bb1-a"), "{md}");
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
    let mixed = format!("Mixed experiments: {} (1), {} (1).", key_of(&ms[0]), key_of(&ms[1]));
    assert!(md.contains(&format!("**Warning.** {mixed}")), "{md}");
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains(&mixed), "the page says it too");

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
    let c = &cells["claude-code:claude-x:high"];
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
    assert!(md.contains("| X · high · Claude Code | ") && md.contains("; 2 matches)"), "{md}");
    assert!(md.contains("| Y · high · Claude Code | ") && md.contains("(one match: no interval)"), "{md}");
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

/// Writes extra fields into the deal a fake match recorded (match.json).
fn change_deal(dir: &Path, fields: Value) {
    let p = dir.join("match.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    for (k, v) in fields.as_object().unwrap() {
        m["deal"][k] = v.clone();
    }
    std::fs::write(&p, m.to_string()).unwrap();
}

fn key_of(dir: &Path) -> String {
    season::experiment_key(&serde_json::from_str(&std::fs::read_to_string(dir.join("match.json")).unwrap()).unwrap())
}

fn ratings_of(out: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(out.join("season-ratings.json")).unwrap()).unwrap()
}

#[test]
fn deals_that_differ_only_in_battles_are_two_experiments() {
    let dir = base("deal-hash");
    let m = dir.join("matches");
    let specs = || [model("claude-x"), house("still")];
    // The same name and pack; the second plays three battles a round, the third says so too and only its note differs.
    let one = fake_match(&m, "one", "bb1", false, "p1", specs(), &["A", "A", "B"], vec![]);
    let three = fake_match(&m, "three", "bb1", false, "p1", specs(), &["A", "A", "B"], vec![]);
    let three_b = fake_match(&m, "three-b", "bb1", false, "p1", specs(), &["B", "A", "B"], vec![]);
    change_deal(&three, json!({"battles": 3, "note": "three battles a round"}));
    change_deal(&three_b, json!({"battles": 3, "note": "another way to say it"}));
    let (k1, k3, k3b) = (key_of(&one), key_of(&three), key_of(&three_b));
    assert_ne!(k1, k3, "the number of battles is part of the deal");
    assert_eq!(k3, k3b, "the note is prose and not part of the key");
    assert!(k1.starts_with("bb1/p1/") && k1.len() == "bb1/p1/".len() + 8, "{k1}");
    assert!(season::names_experiment(&k1, "bb1") && season::names_experiment(&k1, "bb1/p1") && season::names_experiment(&k1, &k1));
    assert!(!season::names_experiment(&k1, "bb") && !season::names_experiment(&k1, &k3));

    // A report of both is refused and lists the two; the deal's name alone doesn't pick one.
    let out = dir.join("out");
    let o = report(&[&one, &three, &three_b], &out, &[]);
    let said = text(&o);
    assert!(!o.status.success() && said.contains("2 different experiments") && said.contains(&format!("{k1} (1 match)")) && said.contains(&format!("{k3} (2 matches)")), "{said}");
    let o = report(&[&one, &three, &three_b], &out, &["--experiment", "bb1"]);
    assert!(!o.status.success() && text(&o).contains("2 different experiments"), "{}", text(&o));
    // The full key picks one; the other is named as left out.
    let o = report(&[&one, &three, &three_b], &out, &["--experiment", &k3]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("left out one:"), "{}", text(&o));
    let r = ratings_of(&out);
    assert_eq!(r["experiments"], json!({ k3.clone(): 2 }));
    assert_eq!(r["match_ids"], json!(["three", "three-b"]));
}

#[test]
fn a_report_warns_when_one_experiment_has_two_engines() {
    let dir = base("engines");
    let m = dir.join("matches");
    let a = fake_match(&m, "e1", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "B"], vec![]);
    let b = fake_match(&m, "e2", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "B", "B"], vec![]);
    for (d, engine, prices) in [(&a, "aaaaaaaaaaaaaaaaaaaa", "2026-12-17.json"), (&b, "bbbbbbbbbbbbbbbbbbbb", "2026-12-17.json")] {
        let p = d.join("match.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        v["versions"]["engine_sha256"] = json!(engine);
        v["versions"]["prices"] = json!(prices);
        std::fs::write(&p, v.to_string()).unwrap();
    }
    let out = dir.join("out");
    let o = report(&[&a, &b], &out, &[]);
    assert!(o.status.success(), "one experiment: the key leaves the engine out\n{}", text(&o));
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    assert!(md.contains("**Warning.** Differing engine: aaaaaaaaaaaa (1), bbbbbbbbbbbb (1)."), "{md}");
    assert!(!md.contains("Differing price file") && !md.contains("Differing guest"), "{md}");
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("<p class=\"note warn\">Differing engine:"), "{page}");
}

#[test]
fn a_season_page_uses_a_ratings_file_only_from_its_own_matches() {
    let dir = base("stale-ratings");
    let m = dir.join("matches");
    let specs = || [model("claude-x"), house("still")];
    let a = fake_match(&m, "ra", "bb1", false, "p1", specs(), &["A", "A", "B"], vec![]);
    let b = fake_match(&m, "rb", "bb1", false, "p1", specs(), &["B", "A", "A"], vec![]);
    let out = dir.join("out");
    let o = report(&[&a], &out, &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(ratings_of(&out)["match_ids"], json!(["ra"]));
    let season = |dirs: &[&PathBuf], extra: &[&str]| {
        let mut args = vec!["season"];
        let names: Vec<String> = dirs.iter().map(|d| d.to_str().unwrap().to_string()).collect();
        args.extend(names.iter().map(String::as_str));
        args.extend(["--out", out.to_str().unwrap()]);
        args.extend(extra);
        let o = bb(&args);
        assert!(o.status.success(), "{}", text(&o));
        (text(&o), std::fs::read_to_string(out.join("season.html")).unwrap())
    };
    // The same matches: the file beside the page is used.
    let (said, page) = season(&[&a], &[]);
    assert!(!said.contains("left out") && page.contains("Ratings fitted") && !page.contains("No ratings file"), "{said}");
    // Other matches: it is not, and one line says why.
    let (said, page) = season(&[&a, &b], &[]);
    assert!(said.contains("season-ratings.json: it was fitted from 1 match, these are 2"), "{said}");
    assert!(page.contains("No ratings file") && !page.contains("Ratings fitted"), "a stale file must not rate these matches");
    // A file named with --ratings is the reader's choice, and the page says it is from other matches.
    let (_, page) = season(&[&a, &b], &["--ratings", out.join("season-ratings.json").to_str().unwrap()]);
    assert!(page.contains("<p class=\"note warn\">The ratings file does not match these matches"), "{page}");
    // A file from before the ids were written is not used from beside the page either.
    let mut old = ratings_of(&out);
    old.as_object_mut().unwrap().remove("match_ids");
    std::fs::write(out.join("season-ratings.json"), old.to_string()).unwrap();
    let (said, page) = season(&[&a], &[]);
    assert!(said.contains("does not list the matches it was fitted from") && page.contains("No ratings file"), "{said}");
    // The ladder writes the ids too (not for house-bot series, which have no match folders).
    let file = dir.join("ladder.json");
    let o = bb(&["ladder", a.to_str().unwrap(), b.to_str().unwrap(), "--resamples", "50", "--out", file.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    let l: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(l["match_ids"], json!(["ra", "rb"]));
}

#[cfg(unix)]
#[test]
fn the_practice_count_does_not_follow_a_link_out_of_the_match() {
    let dir = base("practice");
    let m = fake_match(&dir.join("matches"), "pr", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "B"], vec![]);
    let work = m.join("sides/A/work");
    std::fs::create_dir_all(&work).unwrap();
    // A real folder with two kept records, and no arena log: a lower bound of 2.
    std::fs::create_dir_all(work.join("practice")).unwrap();
    for f in ["1", "2"] {
        std::fs::write(work.join("practice").join(f), "x").unwrap();
    }
    let (cells, _) = season::count(&[m.clone()]).unwrap();
    let c = &cells["claude-code:claude-x:high"];
    assert_eq!((c.practice, c.practice_floor), (2, true));
    // The model's own `work/practice` is a link to a folder elsewhere: the host doesn't count what is in it.
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for f in ["a", "b", "c", "d", "e"] {
        std::fs::write(elsewhere.join(f), "x").unwrap();
    }
    std::fs::remove_dir_all(work.join("practice")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, work.join("practice")).unwrap();
    let (cells, _) = season::count(&[m]).unwrap();
    let c = &cells["claude-code:claude-x:high"];
    assert_eq!((c.practice, c.practice_floor), (0, false));
}

#[test]
fn running_counts_battles_and_rounds_apart() {
    let dir = base("running");
    let m = dir.join("m");
    // Two rounds of three battles. Round 1's second battle ends with a dead script, round 2's third with two errors.
    let csv = |rows: &[&str]| format!("tick,tank,drive,body,turret,fire,ops,outcome\n{}", rows.iter().map(|r| format!("{r}\n")).collect::<String>());
    for k in 1..=2 {
        std::fs::create_dir_all(m.join(format!("rounds/{k}"))).unwrap();
        std::fs::write(m.join(format!("rounds/{k}/summary.json")), json!({"format": "bb1-round/1", "battles": [{}, {}, {}]}).to_string()).unwrap();
        for b in 1..=3 {
            std::fs::create_dir_all(m.join(format!("rounds/{k}/{b}"))).unwrap();
            let rows: Vec<&str> = match (k, b) {
                (1, 2) => vec!["0,west,,,,0,10,ok", "1,west,,,,0,0,dead"],
                (2, 3) => vec!["0,west,,,,0,10,error", "1,west,,,,0,10,error"],
                _ => vec!["0,west,,,,0,10,ok"],
            };
            std::fs::write(m.join(format!("rounds/{k}/{b}/orders.csv")), csv(&rows)).unwrap();
        }
    }
    let res = json!({"rounds": [{"round": 1, "west": "A"}, {"round": 2, "west": "A"}]});
    let r = battlebench::diag::side_running(&m, &res, "A");
    assert_eq!((r.rounds, r.battles), (2, 6));
    assert_eq!((r.dead_battles, r.dead_rounds, r.errors), (1, 1, 2));
    // The files that publish it: a mean a battle and a mean a round, each labelled.
    let mut c = season::Cell::default();
    c.running = r;
    let v = battlebench::report::diagnostics(&c);
    let run = &v["running"];
    assert_eq!((run["errors_a_battle"].as_f64(), run["errors_a_round"].as_f64()), (Some(0.3), Some(1.0)));
    assert_eq!((run["battles"].as_u64(), run["rounds"].as_u64(), run["dead_battles"].as_u64(), run["dead_rounds"].as_u64()), (Some(6), Some(2), Some(1), Some(1)));
    let t = season::diag_text(&c);
    assert_eq!((t.running.as_str(), t.running_round.as_str()), ("0.3 · 0.0 · 0.0 · dead in 1 of 6", "1.0 · 0.0 · 0.0 · dead in 1 of 2"));
}

#[test]
fn a_failed_side_is_out_of_the_means_and_in_the_real_charge() {
    let dir = base("failed-side");
    let m = dir.join("matches");
    let done = vec![
        json!({"phase": "build", "turn": "main", "time_s": 10.0, "ledger": {"usd": 0.5}, "paused_s": 4.0}),
        json!({"phase": "break-1", "turn": "main", "time_s": 20.0, "ledger": {"usd": 0.5}}),
    ];
    let a = fake_match(&m, "ok", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "A", "B"], done);
    // The same cell's second side was void after a long, dear build and a long pause: it must not move the means.
    let gone = vec![json!({"phase": "build", "turn": "main", "time_s": 100.0, "ledger": {"usd": 2.0}, "paused_s": 50.0, "held_s": 30.0})];
    let b = fake_match(&m, "void", "bb1", false, "p1", [model("claude-x"), house("still")], &["B", "B", "B"], gone);
    let p = b.join("result.json");
    let mut r: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    r["sides"]["A"]["label"] = json!("void");
    r["sides"]["A"]["usd"] = json!(2.0);
    std::fs::write(&p, r.to_string()).unwrap();

    let (cells, _) = season::count(&[a.clone(), b.clone()]).unwrap();
    let c = &cells["claude-code:claude-x:high"];
    assert_eq!((c.played, c.completed, c.failures.clone()), (2, 1, vec!["void".to_string()]));
    assert_eq!(c.usd, vec![1.0], "the mean is over the completed side");
    assert_eq!((c.build_usd.clone(), c.build_s.clone(), c.break_s.clone(), c.paused_s, c.held_s), (vec![0.5], vec![10.0], vec![20.0], 4.0, 0.0));
    assert_eq!(c.spent, 3.0, "the real charge is what both sides spent");
    assert_eq!(c.charge(), "API credit $3.00");

    let out = dir.join("out");
    let o = report(&[&a, &b], &out, &[]);
    assert!(o.status.success(), "{}", text(&o));
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    let cost = md.split("## Cost and time per side").nth(1).unwrap();
    let row = cost.lines().find(|l| l.starts_with("| X · high · Claude Code |")).unwrap();
    assert_eq!(row, "| X · high · Claude Code | $1.00 | $0.50 | $0.50 | API credit $3.00 | 10 s | 20 s | 4 s · 0 s | 0 |", "{cost}");
    assert!(cost.contains("means over the cell's completed sides") && cost.contains("Real charge is what all the cell's sides spent"), "{cost}");
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert!(page.contains("API credit $3.00") && page.contains("means over the cell's completed sides"), "the page says it too");
    // A cell whose sides all failed has no means to show, not zeros.
    let mut r: Value = serde_json::from_str(&std::fs::read_to_string(a.join("result.json")).unwrap()).unwrap();
    r["sides"]["A"]["label"] = json!("refused");
    std::fs::write(a.join("result.json"), r.to_string()).unwrap();
    let (cells, _) = season::count(&[a]).unwrap();
    let t = season::cost_text(&cells["claude-code:claude-x:high"]);
    assert_eq!((t.usd.as_str(), t.paused.as_str(), t.practice.as_str(), t.charge.as_str()), ("—", "—", "—", "API credit $1.00"));
}

/// One round of one battle for side A (west), `errors` ticks ending in an error.
fn give_orders(m: &Path, errors: usize) {
    let rows: String = (0..errors.max(1)).map(|t| format!("{t},west,,,,0,10,{}\n", if errors > 0 { "error" } else { "ok" })).collect();
    std::fs::create_dir_all(m.join("rounds/1/1")).unwrap();
    std::fs::write(m.join("rounds/1/summary.json"), json!({"format": "bb1-round/1", "battles": [{}]}).to_string()).unwrap();
    std::fs::write(m.join("rounds/1/1/orders.csv"), format!("tick,tank,drive,body,turret,fire,ops,outcome\n{rows}")).unwrap();
}

#[test]
fn a_failed_side_is_left_out_of_the_diagnostics_and_named() {
    let dir = base("failed-diag");
    let m = dir.join("matches");
    let mut dirs = vec![];
    for (id, label, errors) in [("ok", "completed", 0), ("bad", "refused", 40)] {
        let d = fake_match(&m, id, "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "B", "A"], vec![]);
        let mut r: Value = serde_json::from_str(&std::fs::read_to_string(d.join("result.json")).unwrap()).unwrap();
        r["rounds"] = json!([{"round": 1, "winner": "A", "west": "A"}]);
        if label != "completed" {
            r["label"] = json!("unrated");
            r["sides"]["A"]["label"] = json!(label);
            r["sides"]["A"]["scripts"] = json!([{"round": 1, "script": "sides/A/work/tank.js", "sha256": "abc"}]);
        }
        std::fs::write(d.join("result.json"), r.to_string()).unwrap();
        give_orders(&d, errors);
        dirs.push(d);
    }
    let (cells, _) = season::count(&dirs).unwrap();
    let c = &cells["claude-code:claude-x:high"];
    assert_eq!((c.played, c.completed), (2, 1));
    assert_eq!(c.sides.len(), 1, "Grounded and Size: the completed side only");
    assert_eq!(c.scripts.len(), 0, "the failed side's script does not play the gauntlet");
    assert_eq!((c.running.battles, c.running.rounds, c.running.errors), (1, 1, 0), "Running: the completed side only");
    assert_eq!(c.left_out_text().as_deref(), Some("1 of 2 sides left out (refused)"));
    let v = battlebench::report::diagnostics(c);
    assert_eq!((v["completed_sides"].as_u64(), v["left_out"].clone()), (Some(1), json!(["refused"])));
    assert_eq!(v["running"]["errors_a_battle"].as_f64(), Some(0.0));
    // the report names it beside each diagnostics table, the page too
    let out = dir.join("views");
    let o = report(&[&dirs[0], &dirs[1]], &out, &["--mixed"]);
    assert!(o.status.success(), "{}", text(&o));
    let md = std::fs::read_to_string(out.join("season.md")).unwrap();
    let diag = md.split("## Diagnostics").nth(1).unwrap().split("\n## Limits").next().unwrap();
    assert_eq!(diag.matches("1 of 2 sides left out (refused)").count(), 3, "{diag}");
    let page = std::fs::read_to_string(out.join("season.html")).unwrap();
    assert_eq!(page.matches("<small>1 of 2 sides left out (refused)</small>").count(), 3);
}
