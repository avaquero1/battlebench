//! The stat sheet (src/sheet.rs): made from real stand-in match folders, by the command and by the runner. The numbers
//! are checked against the records' own summaries, the same folder gives the same bytes (and a pinned fixture its
//! hash), the match folder is only read, and the runner writes the sheet when a match ends.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

mod common;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(args: &[&str], config: &Path) -> std::process::Output {
    Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench")])
        .args(args)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", config)
        .env_remove("BB_HOOK")
        .output()
        .unwrap()
}

fn run_ok(args: &[&str], config: &Path) -> String {
    let o = run(args, config);
    assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// A settings file whose views go to `<name>/views`, so a runner's sheet lands there and not in the repository's folder.
fn settings(name: &str) -> (PathBuf, PathBuf) {
    let dir = repo().join("target/test-sheet").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut v: Value = json(&repo().join("config.example.json"));
    v["views"] = dir.join("views").to_str().unwrap().into();
    let f = dir.join("settings.json");
    std::fs::write(&f, v.to_string()).unwrap();
    (f, dir.join("views"))
}

/// A stand-in against a house bot, all five rounds, played by the runner once for every test here.
fn played() -> &'static (PathBuf, PathBuf, PathBuf) {
    static M: OnceLock<(PathBuf, PathBuf, PathBuf)> = OnceLock::new();
    M.get_or_init(|| {
        let (config, views) = settings("runner");
        let dir = repo().join("target/test-sheet/runner/matches/standin-vs-house");
        run_ok(&["match", "--a", "test/standin:ok", "--b", &format!("house:{}", common::top_bot()), "--deal", "test", "--id", "standin-vs-house", "--out", dir.to_str().unwrap()], &config);
        (dir, views, config)
    })
}

/// The damage to `tank` in one battle's record that took no armour. Each hit and zone event says its damage and the
/// armour after it (never below 0), so what it took is the armour before minus the armour after.
fn past_zero(battle: &Path, tank: &str) -> i64 {
    let mut armour = json(&battle.join("map.json"))["rules"]["armour"].as_i64().unwrap();
    let text = std::fs::read_to_string(battle.join("events.jsonl")).unwrap();
    let mut sum = 0;
    for e in text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()) {
        if matches!(e["type"].as_str(), Some("hit" | "zone")) && e["tank"] == tank {
            let after = e["armour"].as_i64().unwrap();
            sum += e["damage"].as_i64().unwrap() - (armour - after);
            armour = after;
        }
    }
    sum
}

fn f64_of(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

#[test]
fn the_runner_writes_the_sheet_when_a_match_ends() {
    let (dir, views, _) = played();
    // beside result.json, and in the views folder (the replay page's folder)
    for f in ["sheet.html", "sheet.json"] {
        assert!(dir.join(f).is_file(), "{f} beside result.json");
    }
    for f in ["standin-vs-house-sheet.html", "standin-vs-house-sheet.json", "OFL.txt"] {
        assert!(views.join(f).is_file(), "{f} in the views folder");
    }
    let log = std::fs::read_to_string(dir.join("runner.log")).unwrap();
    assert!(log.contains("stat sheet: sheet.html and sheet.json written"), "{log}");
    // the sheet is the page of this match: its sides, five rounds, the glossary
    let d = json(&dir.join("sheet.json"));
    assert_eq!(d["format"], "bb1-sheet/1");
    assert_eq!(d["id"], "standin-vs-house");
    assert_eq!(d["rounds"].as_array().unwrap().len(), 5);
    assert_eq!(d["rounds_played"], 5);
    assert_eq!(json(&views.join("standin-vs-house-sheet.json")), d, "the same sheet in both places");
    let page = std::fs::read_to_string(dir.join("sheet.html")).unwrap();
    for g in d["glossary"].as_array().unwrap() {
        assert!(page.contains(&battlebench::viewer::html_escape(g["name"].as_str().unwrap())), "the glossary lists {}", g["name"]);
    }
    for want in ["Tale of the tape", "The whole match", "Round 1 ·", "The breaks", "Not measured", "Glossary"] {
        assert!(page.contains(want), "the page has {want:?}");
    }
    // the stand-in's notes: first two lines as written ("Round k: ...", "Changed: a comment.")
    let note = &d["rounds"][1]["breaks_before"]["A"]["note"];
    assert!(note[0].as_str().unwrap().starts_with("Round 1: ") && note[1] == "Changed: a comment.", "{note}");
}

#[test]
fn the_numbers_agree_with_the_records_own_summaries() {
    let (dir, views, _) = played();
    let d = json(&views.join("standin-vs-house-sheet.json"));
    let result = json(&dir.join("result.json"));
    let mut totals = [[0i64; 4]; 2]; // shots, hits, dealt, taken per slot
    assert_eq!(d["battles_played"], 15, "three battles a round");
    for (k, r) in d["rounds"].as_array().unwrap().iter().enumerate() {
        // a round's numbers are its three battles' added together (the ops' largest is the largest)
        let mut sum = json!({"in_sight_ticks": 0, "result": {"ticks": 0}, "tanks": {}});
        for b in 1..=3 {
            let one = json(&dir.join(format!("rounds/{}/{b}/summary.json", k + 1)));
            let add = |x: &Value, y: &Value| json!(x.as_i64().unwrap_or(0) + y.as_i64().unwrap_or(0));
            sum["in_sight_ticks"] = add(&sum["in_sight_ticks"], &one["in_sight_ticks"]);
            sum["result"]["ticks"] = add(&sum["result"]["ticks"], &one["result"]["ticks"]);
            for tank in ["west", "east"] {
                for f in ["shots", "hits", "zone_damage", "errors"] {
                    sum["tanks"][tank][f] = add(&sum["tanks"][tank][f], &one["tanks"][tank][f]);
                }
                sum["tanks"][tank]["ops_max"] = json!(sum["tanks"][tank]["ops_max"].as_i64().unwrap_or(0).max(one["tanks"][tank]["ops_max"].as_i64().unwrap_or(0)));
            }
        }
        assert_eq!(r["battles"].as_array().map(Vec::len), Some(3), "round {}", k + 1);
        assert_eq!(r["shared"]["in_sight_ticks"], sum["in_sight_ticks"], "round {}", k + 1);
        assert_eq!(r["ticks"], sum["result"]["ticks"]);
        let west = if result["rounds"][k]["west"] == "B" { 1 } else { 0 };
        for (t, tank) in ["west", "east"].iter().enumerate() {
            let slot = ["A", "B"][if t == 0 { west } else { 1 - west }];
            let s = &r[slot];
            let c = &sum["tanks"][tank];
            assert_eq!(s["shooting"]["shots"], c["shots"], "round {} {tank} shots", k + 1);
            assert_eq!(s["shooting"]["hits"], c["hits"], "round {} {tank} hits", k + 1);
            assert_eq!(s["damage"]["zone"], c["zone_damage"], "round {} {tank} zone", k + 1);
            // every shot is a hit, a wall or still flying
            let sh = &s["shooting"];
            assert_eq!(sh["shots"].as_i64(), Some(sh["hits"].as_i64().unwrap() + sh["walls"].as_i64().unwrap() + sh["flying"].as_i64().unwrap()));
            // the bands add up to the shots
            let band = |b: &str, f: &str| sh["by_range"][b][f].as_i64().unwrap();
            assert_eq!(["close", "mid", "far"].iter().map(|b| band(b, "shots")).sum::<i64>(), sh["shots"].as_i64().unwrap());
            assert_eq!(["close", "mid", "far"].iter().map(|b| band(b, "hits")).sum::<i64>(), sh["hits"].as_i64().unwrap());
            // armour at the start minus armour left is the damage taken, shells and zone, less the damage that met no
            // armour (a shell on a tank with less than 10 left, the zone in the tick a shell destroyed it)
            let dm = &s["damage"];
            let past_zero: i64 = (1..=3).map(|b| past_zero(&dir.join(format!("rounds/{}/{b}", k + 1)), tank)).sum();
            assert_eq!(dm["armour_start"].as_i64().unwrap() - dm["armour_left"].as_i64().unwrap(), dm["taken"].as_i64().unwrap() + dm["zone"].as_i64().unwrap() - past_zero, "round {} {tank}", k + 1);
            // what one side dealt the other took, and defence is the other side's shooting
            let o = &r[["B", "A"][if slot == "A" { 0 } else { 1 }]];
            assert_eq!(dm["dealt"], o["damage"]["taken"]);
            assert_eq!(s["defence"]["enemy_shots"], o["shooting"]["shots"]);
            // a gun can't fire more often than it reloads
            assert!(sh["shots"].as_i64().unwrap() <= s["tempo"]["shots_possible"].as_i64().unwrap());
            let ops = &s["script"];
            if !ops.is_null() {
                assert_eq!(ops["ops_max"], c["ops_max"], "round {} {tank} ops max", k + 1);
                assert_eq!(ops["errors"], c["errors"]);
            }
            let i = if slot == "A" { 0 } else { 1 };
            totals[i][0] += sh["shots"].as_i64().unwrap();
            totals[i][1] += sh["hits"].as_i64().unwrap();
            totals[i][2] += dm["dealt"].as_i64().unwrap();
            totals[i][3] += dm["taken"].as_i64().unwrap();
        }
    }
    // the match is the sum of its rounds, and its ratios come from the summed counts
    for (i, slot) in ["A", "B"].iter().enumerate() {
        let m = &d["match"][slot];
        assert_eq!(m["shooting"]["shots"].as_i64(), Some(totals[i][0]));
        assert_eq!(m["shooting"]["hits"].as_i64(), Some(totals[i][1]));
        assert_eq!(m["damage"]["dealt"].as_i64(), Some(totals[i][2]));
        assert_eq!(m["damage"]["taken"].as_i64(), Some(totals[i][3]));
        if totals[i][0] > 0 {
            let want = (totals[i][1] as f64 * 100.0 / totals[i][0] as f64 * 10.0).round() / 10.0;
            assert!((f64_of(&m["shooting"]["accuracy_pct"]) - want).abs() < 0.051, "{} against {want}", m["shooting"]["accuracy_pct"]);
        }
    }
    // the house side has no script numbers; the model side has them
    assert!(d["match"]["B"]["script"].is_null() && !d["match"]["A"]["script"].is_null());
    assert_eq!(d["sides"]["B"]["house"], true);
    assert_eq!(d["sides"]["A"]["lane"], "test/standin");
}

#[test]
fn the_same_folder_gives_the_same_bytes_and_the_folder_is_only_read() {
    let (dir, views, config) = played();
    let tree = |d: &Path| -> Vec<(String, String)> {
        fn walk(d: &Path, base: &Path, out: &mut Vec<(String, String)>) {
            let mut es: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).collect();
            es.sort();
            for p in es {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().to_string();
                if std::fs::symlink_metadata(&p).unwrap().is_dir() {
                    walk(&p, base, out);
                } else if let Ok(b) = std::fs::read(&p) {
                    out.push((rel, sha(&b)));
                }
            }
        }
        let mut v = vec![];
        walk(d, d, &mut v);
        v
    };
    // the arenas' sockets and the like can't be read; the rest must not change
    let before = tree(dir);
    let (a, b) = (repo().join("target/test-sheet/again-1"), repo().join("target/test-sheet/again-2"));
    for o in [&a, &b] {
        let _ = std::fs::remove_dir_all(o);
        let out = run_ok(&["sheet", dir.to_str().unwrap(), "--out", o.to_str().unwrap()], config);
        assert!(out.contains("standin-vs-house-sheet.html") && out.contains("standin-vs-house-sheet.json"), "{out}");
    }
    assert_eq!(before, tree(dir), "the sheet command only reads the match folder");
    for f in ["standin-vs-house-sheet.html", "standin-vs-house-sheet.json"] {
        assert_eq!(std::fs::read(a.join(f)).unwrap(), std::fs::read(b.join(f)).unwrap(), "{f}: two runs, the same bytes");
    }
    // and the data is the same as the runner's, whatever the file it went to
    assert_eq!(json(&a.join("standin-vs-house-sheet.json")), json(&views.join("standin-vs-house-sheet.json")));
}

#[test]
fn nothing_is_fetched_and_the_page_is_small() {
    let (_, views, _) = played();
    let page = std::fs::read_to_string(views.join("standin-vs-house-sheet.html")).unwrap();
    assert!(page.len() < 400_000, "{} bytes", page.len());
    for bad in ["http://", "https://", "<link", "<img", "<iframe", " src=", "@import", "fetch(", "XMLHttpRequest", "WebSocket", "<script"] {
        assert!(!page.contains(bad), "the page holds {bad:?}");
    }
    for (i, _) in page.match_indices("url(") {
        assert!(page[i..].starts_with("url(data:"), "{}", &page[i..i + 40]);
    }
}

/// The sheet of a fixed match, as it was made when this test was written: the stand-in against `still` (seed 7), with a
/// fixed start and end time, one clock for each side and one machine description. A change to the sheet (src/sheet.rs,
/// viewer/sheet.*) changes this on purpose; then take the new hashes from the failure message. A debug and a release
/// build give the same bytes: the sheet depends only on the folder.
const FIXTURE_JSON_SHA256: &str = "fd67a05d88126bde0ec750bffca1b5275c7b47443f8bf79714aa08c40e37bc97";
const FIXTURE_PAGE_SHA256: &str = "2fb493c14437aa3ac435bc1f3e93f0292a8e9fd6cd449b7fab86e6ec28124016";

#[test]
fn the_sheet_of_a_fixed_match_is_as_it_was() {
    let dir = repo().join("target/test-sheet/fixed");
    let _ = std::fs::remove_dir_all(&dir);
    let (config, _) = settings("fixed-settings");
    run_ok(&["match", "--a", "test/standin:ok", "--b", "house:still", "--deal", "test", "--id", "golden", "--seed", "7", "--out", dir.to_str().unwrap()], &config);
    // The test deal's limits are seconds (a 3 s stall). A build too slow for them (a debug build without the dev
    // profile's optimised dependencies, or a very loaded machine) cuts a turn, and the match is another one: say so
    // here rather than as a changed hash.
    for p in json(&dir.join("result.json"))["sides"]["A"]["phases"].as_array().unwrap() {
        assert_eq!(p["ended"], "turn-ended", "the stand-in's {} turn was cut ({}): the build or the machine was too slow for the test deal, so this is not the fixed match", p["phase"], p["ended"]);
    }
    let edit =|file: &str, f: &dyn Fn(&mut Value)| {
        let path = dir.join(file);
        let mut v = json(&path);
        f(&mut v);
        std::fs::write(&path, v.to_string()).unwrap();
    };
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
            // each phase's working time is a wall-clock measurement: it varies with the machine's load
            for p in r["sides"][slot]["phases"].as_array_mut().unwrap() {
                p["time_s"] = 1.0.into();
            }
        }
    });
    let (page, text, _) = battlebench::sheet::render(&dir, None).unwrap();
    assert_eq!(sha(text.as_bytes()), FIXTURE_JSON_SHA256, "the sheet's JSON changed");
    assert_eq!(sha(page.as_bytes()), FIXTURE_PAGE_SHA256, "the sheet's page changed");
}

#[test]
fn the_replay_page_links_to_the_sheet_made_beside_it() {
    let (dir, _, config) = played();
    let (config2, views) = settings("view");
    let _ = config;
    run_ok(&["view", dir.to_str().unwrap()], &config2);
    let page = std::fs::read_to_string(views.join("standin-vs-house.html")).unwrap();
    assert!(page.contains("href=\"standin-vs-house-sheet.html\""), "the replay page links to the sheet");
    assert!(views.join("standin-vs-house-sheet.html").is_file() && views.join("standin-vs-house-sheet.json").is_file(), "and the sheet is beside it");
    // the sheet links back to the replay
    let sheet = std::fs::read_to_string(views.join("standin-vs-house-sheet.html")).unwrap();
    assert!(sheet.contains("href=\"standin-vs-house.html\""));
    // the page of the library call alone, with no sheet, has no link
    let (plain, _) = battlebench::viewer::match_page(dir).unwrap();
    assert!(!plain.contains("-sheet.html"));
}

#[test]
fn a_match_that_is_not_finished_has_no_sheet_and_one_with_no_rounds_has_a_short_one() {
    let (_, _, config) = played();
    // no result.json: not finished
    let none = repo().join("target/test-sheet/unfinished");
    let _ = std::fs::remove_dir_all(&none);
    std::fs::create_dir_all(&none).unwrap();
    std::fs::write(none.join("match.json"), "{}").unwrap();
    let o = run(&["sheet", none.to_str().unwrap(), "--out", repo().join("target/test-sheet/none-out").to_str().unwrap()], config);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("result.json"), "{}", String::from_utf8_lossy(&o.stderr));
    // a side that refuses plays no round: the sheet still has its tale of the tape
    let (cfg, views) = settings("refused");
    let r = repo().join("target/test-sheet/refused/matches/refused");
    run_ok(&["match", "--a", "test/standin:refuse", "--b", "house:still", "--deal", "test", "--id", "refused", "--out", r.to_str().unwrap()], &cfg);
    run_ok(&["sheet", r.to_str().unwrap(), "--out", views.to_str().unwrap()], &cfg);
    let d = json(&views.join("refused-sheet.json"));
    assert_eq!(d["rounds_played"], 0);
    let page = std::fs::read_to_string(views.join("refused-sheet.html")).unwrap();
    assert!(page.contains("Tale of the tape") && page.contains("No rounds were played"));
}

#[test]
fn the_breaks_card_tells_what_each_side_did_from_its_tool_log_and_the_arenas_log() {
    let (dir, _, config) = played();
    let d = json(&dir.join("sheet.json"));
    // the house bot has no story; the stand-in has its build and four breaks
    assert!(d["sides"]["B"]["breaks"].is_null());
    let b = d["sides"]["A"]["breaks"].as_array().unwrap();
    let phases: Vec<&str> = b.iter().map(|p| p["phase"].as_str().unwrap()).collect();
    assert_eq!(phases, ["build", "break-1", "break-2", "break-3", "break-4"]);
    // the arena's lines now carry their time and kind, so they are tied to the phases, and they agree with the commands
    let log = std::fs::read_to_string(dir.join("sides/A/logs/arena.log")).unwrap();
    assert!(log.contains(battlebench::breaks::LOG_SAYS_KIND), "{log}");
    assert!(log.lines().filter(|l| l.starts_with("arena: played")).all(|l| l.contains(" at ") && (l.contains(" vs house bot ") || l.contains(" of round "))), "{log}");
    for p in b {
        assert_eq!(p["battles_from"], "arena log", "{p}");
        assert_eq!(p["battles"], p["battles_in_commands"], "{p}");
        assert!(p["story"].as_str().unwrap().contains(": "), "{p}");
    }
    assert_eq!(b[0]["battles"]["house"], serde_json::json!({"still": 1}));
    assert_eq!(b[1]["battles"]["ghost"], serde_json::json!({"round 1": 1}));
    assert!(b[1]["story"].as_str().unwrap().contains("read the record"), "{}", b[1]["story"]);
    assert_eq!(b[1]["note"]["words"], battlebench::breaks::note_words(&std::fs::read_to_string(dir.join("sides/A/work/notes/round-1.md")).unwrap()));
    // the season report still counts the practice battles from the new lines
    let total: u64 = log.lines().filter_map(|l| l.strip_prefix("arena: played ")?.split(' ').next()?.parse::<u64>().ok()).sum();
    assert_eq!(total, b.iter().map(|p| p["battles"]["total"].as_u64().unwrap()).sum::<u64>());
    let page = std::fs::read_to_string(dir.join("sheet.html")).unwrap();
    for want in ["The build", "Break 1, after round 1", "What it did", "its note ·"] {
        assert!(page.contains(want), "the page has {want:?}");
    }

    // an older match, whose arena log has no times, still gets its sheet: the battles come from the commands
    let old = repo().join("target/test-sheet/old-log");
    let _ = std::fs::remove_dir_all(&old);
    let cp = Command::new("cp").args(["-a", dir.to_str().unwrap(), old.to_str().unwrap()]).status().unwrap();
    assert!(cp.success());
    let old_log: String = log
        .lines()
        .map(|l| match l.strip_prefix("arena: played ") {
            Some(r) => format!("arena: played {}\n", r.split(" at ").next().unwrap()),
            None => l.replace(&format!("; {}", battlebench::breaks::LOG_SAYS_KIND), "; counts practice battles") + "\n",
        })
        .collect();
    assert!(!old_log.contains(" at 20"), "{old_log}");
    std::fs::write(old.join("sides/A/logs/arena.log"), &old_log).unwrap();
    let out = repo().join("target/test-sheet/old-log-out");
    let _ = std::fs::remove_dir_all(&out);
    run_ok(&["sheet", old.to_str().unwrap(), "--out", out.to_str().unwrap()], config);
    let o = json(&out.join("standin-vs-house-sheet.json"));
    for (p, q) in o["sides"]["A"]["breaks"].as_array().unwrap().iter().zip(b) {
        assert_eq!(p["battles_from"], "commands");
        assert_eq!(p["battles"], q["battles"], "the commands say what the arena said");
    }
}

#[test]
fn a_note_over_the_cap_is_kept_and_flagged() {
    let (cfg, views) = settings("long-note");
    let dir = repo().join("target/test-sheet/long-note/matches/long-note");
    run_ok(&["match", "--a", "test/standin:long-note", "--b", "house:still", "--deal", "test", "--id", "long-note", "--out", dir.to_str().unwrap()], &cfg);
    // the runner keeps the whole note and flags it in result.json, so the replay page shows the flag by its round
    let note = std::fs::read_to_string(dir.join("sides/A/work/notes/round-1.md")).unwrap();
    assert_eq!(battlebench::breaks::note_words(&note), 90);
    let res = json(&dir.join("result.json"));
    let flags: Vec<&str> = res["sides"]["A"]["flags"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(flags.contains(&"break-1: the note is over 80 words (90)"), "{flags:?}");
    assert!(!flags.iter().any(|f| f.starts_with("break-2: the note")), "{flags:?}");
    let (data, _) = battlebench::viewer::match_page(&dir).unwrap();
    assert!(data.contains("the note is over 80 words (90)"), "the replay page carries the flag");
    // the sheet shows the whole note, its words and the mark
    run_ok(&["sheet", dir.to_str().unwrap(), "--out", views.to_str().unwrap()], &cfg);
    let d = json(&views.join("long-note-sheet.json"));
    let n = &d["sides"]["A"]["breaks"][1]["note"];
    assert_eq!(n["words"], 90);
    assert_eq!(n["over_cap"], true);
    assert_eq!(n["text"], note.trim());
    let page = std::fs::read_to_string(views.join("long-note-sheet.html")).unwrap();
    assert!(page.contains("over 80 words") && page.contains("word90"));
    // the tale of the tape prints each side's flags: the flagged side's line, "none" for the side with no flag (a house bot has none to show)
    let tape = page.split("<h2>Tale of the tape</h2>").nth(1).unwrap().split("</section>").next().unwrap();
    assert!(tape.contains("<span class=\"flag\">break-1: the note is over 80 words (90)</span>"), "{tape}");
    assert_eq!(d["sides"]["A"]["flags"], res["sides"]["A"]["flags"], "the sheet's data carries the flags too");
    assert!(tape.contains(">Flags<"), "the row has its glossary name");
}

#[test]
fn every_number_has_one_definition() {
    let keys: Vec<&str> = battlebench::sheet::GLOSSARY.iter().map(|g| g.0).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), keys.len(), "a glossary key is used twice");
    let names: Vec<&str> = battlebench::sheet::GLOSSARY.iter().map(|g| g.1).collect();
    let mut n = names.clone();
    n.sort();
    n.dedup();
    assert_eq!(n.len(), names.len(), "two numbers have one name");
    // every row's caption on the page is a glossary name
    let (_, views, _) = played();
    let page = std::fs::read_to_string(views.join("standin-vs-house-sheet.html")).unwrap();
    let mut seen = 0;
    for part in page.split("<div class=\"cap\">").skip(1) {
        let cap = &part[..part.find("</div>").unwrap()];
        if cap.starts_with("Model") || cap.starts_with("Lane") || cap.starts_with("Effort") {
            continue;
        }
        let name = cap.split(" · ").next().unwrap();
        assert!(names.iter().any(|g| battlebench::viewer::html_escape(g) == name), "{cap:?} has no glossary entry");
        seen += 1;
    }
    assert!(seen > 30, "{seen} captions");
}

/// The match folder of `played`, turned into the shape a match had when a round was one battle: each round's battle 1
/// becomes the round's record (`rounds/k/`), and result.json's rounds are that battle's results.
fn one_battle_copy(name: &str) -> PathBuf {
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
    let (dir, _, _) = played();
    let old = repo().join("target/test-sheet").join(name);
    let _ = std::fs::remove_dir_all(&old);
    copy_tree(dir, &old);
    let mut res = json(&old.join("result.json"));
    for r in res["rounds"].as_array_mut().unwrap() {
        let k = r["round"].as_u64().unwrap();
        let round = old.join(format!("rounds/{k}"));
        for f in ["summary.json", "summary.md"] {
            std::fs::remove_file(round.join(f)).unwrap();
        }
        for e in std::fs::read_dir(round.join("1")).unwrap().flatten() {
            std::fs::rename(e.path(), round.join(e.file_name())).unwrap();
        }
        for b in 1..=3 {
            std::fs::remove_dir_all(round.join(b.to_string())).unwrap();
        }
        let b = r["battles"][0].clone();
        for f in ["winner", "how", "ticks", "armour", "margin"] {
            r[f] = b[f].clone();
        }
        let o = r.as_object_mut().unwrap();
        o.remove("battles");
        o.remove("points");
    }
    std::fs::write(old.join("result.json"), res.to_string()).unwrap();
    old
}

#[test]
fn a_match_from_when_a_round_was_one_battle_still_has_its_sheet_and_page() {
    let old = one_battle_copy("one-battle");
    let d = battlebench::sheet::sheet_data(&old).unwrap();
    assert_eq!((d["rounds_played"].as_u64(), d["battles_played"].as_u64()), (Some(5), Some(5)));
    let r = &d["rounds"][0];
    assert!(r["battles"].is_null() && r["A"]["shooting"]["first_hit"].get("rounds_with_a_hit").is_none(), "one battle's numbers: {r}");
    let page = battlebench::sheet::sheet_page(&d, None);
    assert!(page.contains("Round 1 ·") && !page.contains("on battle points"));
    let (_, v) = battlebench::viewer::match_page(&old).unwrap();
    let rounds = v["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 5, "one entry a round");
    assert!(rounds.iter().all(|e| e["nb"] == 1));
    assert_eq!(battlebench::viewer::battle_dirs(&old, 2).unwrap(), ["rounds/2"]);
}

/// The match of `played`, copied, with round 1 made a drawn round: battle 2 a draw, 1½ points each.
fn draw_copy(name: &str) -> PathBuf {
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
    let (dir, _, _) = played();
    let d = repo().join("target/test-sheet").join(name);
    let _ = std::fs::remove_dir_all(&d);
    copy_tree(dir, &d);
    let mut res = json(&d.join("result.json"));
    let r = &mut res["rounds"][0];
    r["winner"] = Value::Null;
    r["points"] = json!({"A": "1.5", "B": "1.5"});
    r["battles"][1]["winner"] = Value::Null;
    std::fs::write(d.join("result.json"), res.to_string()).unwrap();
    d
}

#[test]
fn each_rounds_best_of_three_score_is_on_the_replay_page_and_agrees_with_the_summary() {
    let (dir, _, _) = played();
    let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
    let res = json(&dir.join("result.json"));
    let (page, d) = battlebench::viewer::match_page(dir).unwrap();
    for r in res["rounds"].as_array().unwrap() {
        let k = r["round"].as_u64().unwrap();
        let (a, b) = (r["points"]["A"].as_str().unwrap(), r["points"]["B"].as_str().unwrap());
        // summary.md's line for the round, and the page's data and text, say the same points
        assert!(summary.contains(&format!("- Round {k}: ")) && summary.contains(&format!("points A {a} B {b}")), "round {k}: {summary}");
        let half = |s: &str| (s.parse::<f64>().unwrap() * 2.0) as u64;
        for e in d["rounds"].as_array().unwrap().iter().filter(|e| e["k"] == k) {
            assert_eq!(e["rp"], json!([half(a), half(b)]), "round {k}");
        }
        let words = battlebench::viewer::round_score_text(half(a), half(b));
        assert!(page.contains(&format!("Round {k}: ")) && page.contains(&format!(", {words} on battle points")), "round {k}: {words}");
    }
}

#[test]
fn a_drawn_round_reads_one_and_a_half_each() {
    let d = draw_copy("draw");
    let (page, data) = battlebench::viewer::match_page(&d).unwrap();
    assert_eq!(data["rounds"][0]["rp"], json!([3, 3]));
    assert_eq!(data["rounds"][0]["rw"], Value::Null);
    assert!(page.contains("Round 1: a draw, 1½–1½ on battle points"), "the page's text");
    // the words the page's script uses for a score are the same rule
    assert_eq!(battlebench::viewer::round_score_text(4, 2), "2–1");
    assert_eq!(battlebench::viewer::round_score_text(1, 5), "½–2½");
    assert_eq!(battlebench::viewer::round_score_text(6, 0), "3–0");
}

#[test]
fn the_replay_page_and_the_sheet_carry_the_canary() {
    let (dir, _, _) = played();
    let line = format!("<!-- {} -->", battlebench::record::CANARY);
    let (page, _) = battlebench::viewer::match_page(dir).unwrap();
    assert!(page.starts_with(&format!("<!doctype html>\n{line}\n")), "the replay page");
    let s = battlebench::sheet::sheet_data(dir).unwrap();
    assert!(battlebench::sheet::sheet_page(&s, None).starts_with(&format!("<!doctype html>\n{line}\n")), "the sheet");
}

#[test]
fn the_sheet_writes_round_points_as_numbers_and_a_half_for_a_draw() {
    let (dir, _, _) = played();
    let s = battlebench::sheet::sheet_data(dir).unwrap();
    for r in s["rounds"].as_array().unwrap() {
        assert!(r["points"]["A"].is_number() && r["points"]["B"].is_number(), "{}", r["points"]);
    }
    let d = draw_copy("draw-sheet");
    let s = battlebench::sheet::sheet_data(&d).unwrap();
    assert_eq!(s["rounds"][0]["points"], json!({"A": 1.5, "B": 1.5}));
    let sheet = battlebench::sheet::sheet_page(&s, None);
    assert!(sheet.contains("Round 1 · a draw · 1½ – 1½ on battle points"), "the sheet's round title");
}

#[test]
fn the_sheet_says_the_units_and_the_side_name_once() {
    let (dir, _, _) = played();
    let s = battlebench::sheet::sheet_data(dir).unwrap();
    let page = battlebench::sheet::sheet_page(&s, None);
    assert!(page.contains("5 rounds, 15 battles."), "the whole match");
    assert!(!page.contains("rounds of 15"));
    // damage and armour in armour points (the sheet groups thousands with a narrow space)
    for unit in [" armour</span>", " armour<small>and zone "] {
        assert!(page.contains(unit), "no {unit:?}");
    }
    let start = s["match"]["A"]["damage"]["armour_start"].as_i64().unwrap().to_string();
    let grouped: String = start.chars().enumerate().flat_map(|(i, c)| if i > 0 && (start.len() - i) % 3 == 0 { vec!['\u{202f}', c] } else { vec![c] }).collect();
    assert!(page.contains(&format!(" of {grouped} armour")), "armour left has its unit");
    // a stand-in's name says its plan once: plan "stand-in" is "stand-in", not "stand-in stand-in"
    let name = |m: &str| battlebench::viewer::side_names(&json!({"kind": "lane", "lane": "test/standin", "model": m})).0;
    assert_eq!((name("stand-in"), name("ok")), ("stand-in".to_string(), "stand-in ok".to_string()));
}

#[test]
fn the_sheet_uses_plain_words_for_ops_endings_flying_shells_and_ticks() {
    let (dir, _, _) = played();
    let s = battlebench::sheet::sheet_data(dir).unwrap();
    let page = battlebench::sheet::sheet_page(&s, None);
    // ops: a unit and one decimal (the model's median is in the tens of thousands or millions), the largest "in one tick"
    assert!(page.contains(" ops<small>most ") && page.contains(" in one tick</small>"), "ops row");
    assert!(!page.contains(".0<small>most ") && !page.contains(".5<small>most "), "a raw ops median");
    // how a battle ended: words, not the engine's "destroyed" or "time"
    assert!(page.contains("Battle 1: "), "a round's battle lines");
    for raw in [" · destroyed · ", " · time · ", " · both-destroyed · "] {
        assert!(!page.contains(raw), "{raw:?} on the page");
    }
    assert!(page.contains("by destroying the enemy (") || page.contains("on armour at the time limit (") || page.contains("a draw"), "an ending in words");
    // shells in the air at the end
    assert!(page.contains("more still in the air at the end") && !page.contains("still flying"));
    // ticks: a pointer to the Time entry
    assert!(page.contains("A tick is 1/20 of a second: see <a href=\"#glossary\">Time in the glossary</a>"), "the pointer to Time");
    assert!(page.contains("<dt>Time</dt>"), "and the entry it points to");
}

/// tools/view-check.mjs on the replay page and the sheet, at a phone's two widths and a desktop's: nothing in the top
/// bar overlaps or is cut off, nothing runs past the score card, the round scores show, and the sheet (a page with no
/// playback) gets its full-page screenshots and report. Needs node and chromium; without them the test says so and
/// passes.
#[test]
fn view_check_sees_no_overlap_at_360_412_and_1440_and_reads_the_sheet() {
    let have = |cmd: &str| Command::new(cmd).arg("--version").output().is_ok_and(|o| o.status.success());
    let chromium = std::env::var("CHROMIUM").unwrap_or_else(|_| "chromium".into());
    if !have("node") || !have(&chromium) {
        eprintln!("view-check skipped: node or {chromium} is not here");
        return;
    }
    let (dir, _, _) = played();
    let (config, views) = settings("view-check");
    run_ok(&["view", dir.to_str().unwrap()], &config);
    let check = |page: &str, size: &str, out: &str| -> Value {
        let out = views.join(out);
        let o = Command::new("node")
            .arg(repo().join("tools/view-check.mjs"))
            .args([views.join(page).to_str().unwrap(), "--size", size, "--dpr", "2", "--play", "1", "--round", "3", "--out", out.to_str().unwrap()])
            .output()
            .unwrap();
        let report = json(&out.join("report.json"));
        assert!(o.status.success(), "{page} at {size}: {report}\n{}", String::from_utf8_lossy(&o.stderr));
        report
    };
    for size in ["360x800", "412x915", "1440x900"] {
        let r = check("standin-vs-house.html", size, &format!("replay-{size}"));
        assert_eq!(r["top"]["overlaps"], json!([]), "{size}");
        assert_eq!(r["top"]["cut"], json!([]), "{size}");
        assert_eq!(r["top"]["spill"], json!([]), "{size}");
        assert_eq!(r["errors"], json!([]), "{size}");
        assert_eq!(r["requests"], json!([]), "{size}");
        // rounds 1 and 2 are seen: their scores show, as the pips' captions (and the desktop's round pills)
        let scores: Vec<String> = r["top"]["round_scores"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        assert!(scores.iter().any(|s| s.starts_with("1: ")) && scores.iter().any(|s| s.starts_with("2: ")), "{size}: {scores:?}");
    }
    let r = check("standin-vs-house-sheet.html", "412x915", "sheet-412");
    assert_eq!(r["kind"], "no playback");
    assert_eq!((r["errors"].clone(), r["requests"].clone()), (json!([]), json!([])));
    assert_eq!(r["layout"]["scrollW"], r["layout"]["innerW"]);
    let files = r["screenshots"]["open"]["files"].as_array().unwrap();
    assert!(!files.is_empty() && files.iter().all(|f| views.join("sheet-412").join(f.as_str().unwrap()).is_file()));
}

/// A round's score is on the pages once its last battle has played, the last round's too: the viewer opens round 5 and
/// steps to the end of its last battle (`--end`); before that round 5 shows no score, and rounds 1 to 4 do.
#[test]
fn the_last_rounds_score_shows_once_its_last_battle_has_played() {
    let have = |cmd: &str| Command::new(cmd).arg("--version").output().is_ok_and(|o| o.status.success());
    let chromium = std::env::var("CHROMIUM").unwrap_or_else(|_| "chromium".into());
    if !have("node") || !have(&chromium) {
        eprintln!("view-check skipped: node or {chromium} is not here");
        return;
    }
    let (dir, _, _) = played();
    let (config, views) = settings("view-check-end");
    run_ok(&["view", dir.to_str().unwrap()], &config);
    let scores = |extra: &[&str], out: &str| -> Vec<String> {
        let out = views.join(out);
        let o = Command::new("node")
            .arg(repo().join("tools/view-check.mjs"))
            .args([views.join("standin-vs-house.html").to_str().unwrap(), "--size", "412x915", "--dpr", "1", "--play", "1", "--round", "5", "--out", out.to_str().unwrap()])
            .args(extra)
            .output()
            .unwrap();
        let report = json(&out.join("report.json"));
        assert!(o.status.success(), "{report}\n{}", String::from_utf8_lossy(&o.stderr));
        report["top"]["round_scores"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
    };
    let before = scores(&[], "before");
    assert!((1..=4).all(|k| before.iter().any(|s| s.starts_with(&format!("{k}: ")))), "rounds 1 to 4 are seen: {before:?}");
    assert!(!before.iter().any(|s| s.starts_with("5: ")), "round 5 is not played yet: {before:?}");
    let after = scores(&["--end"], "after");
    assert!(after.iter().any(|s| s.starts_with("5: ")), "round 5 after its last battle: {after:?}");
}

/// The match of `played`, copied to `target/test-sheet/<name>`, with `edit` applied to its result.json.
fn played_copy(name: &str, edit: &dyn Fn(&mut Value)) -> PathBuf {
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
    let (dir, _, _) = played();
    let d = repo().join("target/test-sheet").join(name);
    let _ = std::fs::remove_dir_all(&d);
    copy_tree(dir, &d);
    let mut res = json(&d.join("result.json"));
    edit(&mut res);
    std::fs::write(d.join("result.json"), res.to_string()).unwrap();
    d
}

#[test]
fn a_retry_is_counted_once_and_each_side_has_its_own_plan_window() {
    let d = played_copy("retry-window", &|res| {
        // break 2 of side A gets a retry: its row holds the phase's ledger so far, the main turn's included
        let rows = res["sides"]["A"]["phases"].as_array_mut().unwrap();
        let at = rows.iter().position(|p| p["phase"] == "break-2").unwrap();
        let mut retry = rows[at].clone();
        retry["turn"] = json!("retry");
        let l = &mut retry["ledger"];
        l["usd"] = json!(l["usd"].as_f64().unwrap() * 2.0);
        l["requests"] = json!(l["requests"].as_i64().unwrap() * 2);
        for v in l["tokens"].as_object_mut().unwrap().values_mut() {
            *v = json!(v.as_i64().unwrap() * 2);
        }
        rows.insert(at + 1, retry);
        res["sides"]["A"]["window"] = json!({"pct": 6.0, "match_pct": 8.0, "how": "split by output tokens"});
    });
    let res = json(&d.join("result.json"));
    let rows = res["sides"]["A"]["phases"].as_array().unwrap();
    // the phase's figures are its last row's
    let mut last: std::collections::BTreeMap<String, &Value> = Default::default();
    for p in rows {
        last.insert(p["phase"].as_str().unwrap().to_string(), &p["ledger"]);
    }
    let out: i64 = last.values().map(|l| l["tokens"]["output"].as_i64().unwrap()).sum();
    let reqs: i64 = last.values().map(|l| l["requests"].as_i64().unwrap()).sum();
    let d2 = battlebench::sheet::sheet_data(&d).unwrap();
    let a = &d2["sides"]["A"];
    assert_eq!((a["tokens"]["output"].as_i64(), a["tokens"]["requests"].as_i64()), (Some(out), Some(reqs)));
    let main_usd = rows.iter().find(|p| p["phase"] == "break-2").unwrap()["ledger"]["usd"].as_f64().unwrap();
    let brk = &d2["rounds"][2]["breaks_before"]["A"];
    assert!((brk["usd"].as_f64().unwrap() - 2.0 * main_usd).abs() < 1e-4, "break 2: {brk}");
    // the Breaks card: the retry's row is its own part
    let story: Vec<&Value> = a["breaks"].as_array().unwrap().iter().filter(|b| b["phase"] == "break-2").collect();
    assert_eq!(story.len(), 2);
    assert!((story[1]["usd"].as_f64().unwrap() - main_usd).abs() < 1e-6, "{}", story[1]);
    // the side's own share of the plan window, and the match's rise once
    assert_eq!((a["window_pct"].as_f64(), a["window_match_pct"].as_f64()), (Some(6.0), Some(8.0)));
    let page = battlebench::sheet::sheet_page(&d2, None);
    assert!(page.contains("6.0%<small>of the plan window</small>") && page.matches("8.0%<small>of the plan window, both sides</small>").count() == 1);
}

#[test]
fn a_new_round_of_one_battle_keeps_its_ending() {
    let d = played_copy("one-battle-new", &|res| {
        for r in res["rounds"].as_array_mut().unwrap() {
            let b = r["battles"][0].clone();
            r["battles"] = json!([b]);
            r["winner"] = b["winner"].clone();
            r["points"] = if b["winner"].is_null() { json!({"A": "0.5", "B": "0.5"}) } else { json!({"A": if b["winner"] == "A" { "1" } else { "0" }, "B": if b["winner"] == "B" { "1" } else { "0" }}) };
        }
    });
    for k in 1..=5 {
        let s = d.join(format!("rounds/{k}/summary.json"));
        let mut v = json(&s);
        v["battles"].as_array_mut().unwrap().truncate(1);
        std::fs::write(&s, v.to_string()).unwrap();
        for b in 2..=3 {
            std::fs::remove_dir_all(d.join(format!("rounds/{k}/{b}"))).unwrap();
        }
    }
    let res = json(&d.join("result.json"));
    let s = battlebench::sheet::sheet_data(&d).unwrap();
    assert_eq!(s["battles_played"], 5);
    for (r, want) in s["rounds"].as_array().unwrap().iter().zip(res["rounds"].as_array().unwrap()) {
        let b = &want["battles"][0];
        assert_eq!((&r["how"], &r["margin"], &r["armour"]), (&b["how"], &b["margin"], &b["armour"]), "round {}", r["round"]);
        assert!(r["how"].is_string());
    }
    let page = battlebench::sheet::sheet_page(&s, None);
    assert!(!page.contains(" ·  · "), "a round title with no ending");
}

#[test]
fn a_round_summary_with_no_battles_is_an_error_that_names_it() {
    let d = played_copy("no-battles", &|_| {});
    let s = d.join("rounds/2/summary.json");
    let mut v = json(&s);
    v["battles"] = json!([]);
    std::fs::write(&s, v.to_string()).unwrap();
    let e = battlebench::sheet::sheet_data(&d).unwrap_err();
    assert!(e.contains("rounds/2/summary.json") && e.contains("no battles"), "{e}");
    let e = battlebench::viewer::match_page(&d).unwrap_err();
    assert!(e.contains("rounds/2/summary.json"), "{e}");
}
