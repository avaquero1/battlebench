//! The host never follows a link, a FIFO or a device in a folder the model controls (src/hostfile.rs). The stand-in
//! lane's `evil-*` plans leave them in the side's `/work`, as a model could (lanes/test/standin/box/standin.sh), and each
//! test checks one thing the host used to do through them: copy a host file into the match folder, write round records
//! into a host folder, overwrite a host file with the side's script, show a linked file on the replay page. The targets
//! are dummy files in a throwaway folder. A last test plays a normal match to show the checks leave normal play alone.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::Value;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// One match at a time (the machine's rule: at most 3 battle processes at once).
static ONE: Mutex<()> = Mutex::new(());

/// The throwaway folder a match's evil plan points its links at: canary files that the box could never open itself.
fn target(name: &str) -> PathBuf {
    let t = repo().join("target/test-host-files").join(name).join("host");
    let _ = std::fs::remove_dir_all(t.parent().unwrap());
    std::fs::create_dir_all(t.join("dir")).unwrap();
    std::fs::write(t.join("host-secret.js"), "// CANARY-HANDIN-5b1e9c: a host file the box could never open\nfunction tick(view) { return { drive: 0 }; }\n").unwrap();
    std::fs::write(t.join("overwrite-me.txt"), "ORIGINAL-OVERWRITE-TARGET-CANARY-71aa\n").unwrap();
    std::fs::write(t.join("dir/summary.md"), "ORIGINAL-SUMMARY-CANARY-33cc\n").unwrap();
    std::fs::write(t.join("host-note.txt"), "CANARY-NOTE-0d44: host text the replay page must never show\n").unwrap();
    t
}

/// Plays side A as `a` against side B as the stand-in's `ok`. Returns the match folder and its result.json.
fn play(a: &str, name: &str, host: &Path) -> (PathBuf, Value) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let out = host.parent().unwrap().join("match");
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", &format!("test/standin:{a}"), "--b", "test/standin:ok", "--deal", "test", "--id", name, "--out"])
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", repo().join("config.example.json"))
        .env("BB_STANDIN_TARGET", host)
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    // a match the runner can't go on with exits non-zero, with its void result.json
    let r = std::fs::read_to_string(out.join("result.json")).unwrap_or_else(|e| panic!("no result.json ({e}): {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)));
    let r = serde_json::from_str(&r).unwrap();
    (out, r)
}

/// Every file under `dir` that holds `needle` (links are not followed).
fn holding(dir: &Path, needle: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let t = e.file_type().unwrap();
        if t.is_dir() {
            holding(&e.path(), needle, out);
        } else if t.is_file() && std::fs::read(e.path()).map(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes())).unwrap_or(false) {
            out.push(e.path());
        }
    }
}

fn said(r: &Value) -> String {
    format!("{} {}", r["error"], r["sides"]["A"]["flags"])
}

/// A side whose tank.js is a link or a special file has failed its build, like a side with no tank.js: the match is
/// unrated, the other side completed, and the match is not void (a side must not be able to void a match it is losing).
fn assert_side_failed(r: &Value) {
    assert_eq!(r["label"], "unrated", "{r:#}");
    assert_eq!(r["sides"]["A"]["label"], "no-script", "{r:#}");
    assert_eq!(r["sides"]["B"]["label"], "completed", "{r:#}");
    assert!(r["error"].is_null(), "{r:#}");
    assert!(r["rounds"].as_array().unwrap().is_empty(), "nothing was played: {r:#}");
}

#[test]
fn a_linked_tank_js_is_not_copied_and_the_side_fails() {
    let host = target("tank-link");
    let (out, r) = play("evil-tank", "tank-link", &host);
    assert_side_failed(&r);
    assert!(said(&r).contains("tank.js: is a symbolic link"), "the reason is on the record: {}", said(&r));
    assert!(!out.join("sides/A/handed-in/build.js").exists(), "nothing was copied from the linked file");
    let mut hits = vec![];
    holding(&out, "CANARY-HANDIN-5b1e9c", &mut hits);
    assert!(hits.is_empty(), "the host file's text is in the match folder: {hits:?}");
    let check = std::fs::read_to_string(out.join("sides/A/phases/build/check.txt")).unwrap();
    assert!(check.contains("symbolic link"), "{check}");
    let phase: Value = serde_json::from_str(&std::fs::read_to_string(out.join("sides/A/phases/build/phase.json")).unwrap()).unwrap();
    assert_ne!(phase["ended"], "void", "the turn did not end as a fault of the host: {phase:#}");
}

#[test]
fn a_tank_js_that_links_inside_the_box_is_refused_too() {
    let host = target("tank-abs");
    let (out, r) = play("evil-abs", "tank-abs", &host);
    assert_side_failed(&r);
    assert!(said(&r).contains("symbolic link"), "{}", said(&r));
    assert!(!out.join("sides/A/handed-in/build.js").exists());
}

#[test]
fn a_fifo_for_tank_js_is_refused_and_does_not_hang_the_runner() {
    let host = target("tank-fifo");
    let (out, r) = play("evil-fifo", "tank-fifo", &host);
    assert_side_failed(&r);
    assert!(said(&r).contains("FIFO"), "{}", said(&r));
    assert!(!out.join("sides/A/handed-in/build.js").exists());
}

#[test]
fn a_linked_tank_js_in_a_break_keeps_the_previous_script_and_the_match_is_rated() {
    let host = target("tank-break");
    let (out, r) = play("evil-break", "tank-break", &host);
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!(r["sides"]["A"]["label"], "completed", "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5);
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-2: host file refused") && flags.contains("break-2: kept the previous script"), "{flags}");
    assert!(!out.join("sides/A/handed-in/break-2.js").exists(), "nothing was copied from the linked file");
}

/// A side that broke the host's write into its own work/ after round `k` (review #2, the lead's call in decisions.md):
/// its own failure, not the match's. The rounds up to k keep their score, the later rounds are played with no script
/// for the side (the pack's empty tank.js) and it has no more breaks, and the match is rated. The side is labelled failed,
/// with the reason, so the season's diagnostics leave it out of their means and name it (design 5.5).
fn assert_records_refused(out: &Path, r: &Value, k: u64, what: &str) {
    assert_eq!(r["label"], "rated", "{r:#}");
    assert!(r["error"].is_null(), "{r:#}");
    assert_eq!(r["sides"]["A"]["label"], "records-refused", "{r:#}");
    assert_eq!(r["sides"]["A"]["failed"], true, "{r:#}");
    assert_eq!(r["sides"]["B"]["label"], "completed", "{r:#}");
    assert_eq!(r["winner"], if r["score"]["A"] == r["score"]["B"] { "draw" } else if r["score"]["A"].as_u64() > r["score"]["B"].as_u64() { "A" } else { "B" }, "{r:#}");
    let (cells, played) = battlebench::season::count(&[out.to_path_buf()]).unwrap();
    assert_eq!(played.len(), 1);
    assert_eq!(played[0].label, "rated", "the season rates the match");
    let left: Vec<String> = cells.values().flat_map(|c| c.failures.clone()).collect();
    assert_eq!(left, ["records-refused"], "the side is left out of the means and named");
    for c in cells.values() {
        assert_eq!(c.sides.len() as u32, c.completed, "Grounded and Size: completed sides only ({})", c.display_name());
        assert_eq!(c.scripts.len() as u32, c.completed, "the gauntlet: completed sides only ({})", c.display_name());
        assert_eq!(c.matches.iter().sum::<u32>(), c.played, "the match counts in the record of every side ({})", c.display_name());
    }
    let c = cells.values().find(|c| !c.failures.is_empty()).unwrap();
    assert!(c.left_out_text().is_some_and(|t| t.ends_with("left out (records-refused)")), "{:?}", c.left_out_text());
    let md = battlebench::report::markdown("t", &cells, &played, &serde_json::json!({}));
    assert!(md.contains("completed 0 of 1 (records-refused); those matches are still rated."), "{md}");
    let rounds = r["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 5, "every round is played: {r:#}");
    let won = |s: &str| rounds.iter().filter(|x| x["winner"] == s).count() as u64;
    assert_eq!((r["score"]["A"].as_u64(), r["score"]["B"].as_u64()), (Some(won("A")), Some(won("B"))), "{r:#}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains(&format!("round {k}: records not delivered (the side's own failure)")) && flags.contains(what) && flags.contains("symbolic link"), "{flags}");
    let pack = std::fs::read(repo().join("pack/tank.js")).unwrap();
    for s in r["sides"]["A"]["scripts"].as_array().unwrap() {
        let later = s["round"].as_u64().unwrap() > k;
        assert_eq!(s["script"].as_str().unwrap().ends_with("no-script.js"), later, "{s}");
        if later {
            assert_eq!(std::fs::read(out.join(s["script"].as_str().unwrap())).unwrap(), pack, "a no-script round plays the pack's empty script");
        }
    }
    let phases: Vec<String> = r["sides"]["A"]["phases"].as_array().unwrap().iter().map(|p| p["phase"].as_str().unwrap().to_string()).collect();
    assert!(phases.iter().all(|p| p == "build" || p["break-".len()..].parse::<u64>().unwrap() < k), "no break after round {k}: {phases:?}");
    assert!(r["sides"]["B"]["phases"].as_array().unwrap().iter().any(|p| p["phase"] == "break-4"), "the other side plays on with its breaks");
}

#[test]
fn round_records_are_not_written_into_a_linked_folder() {
    let host = target("rounds-link");
    let (out, r) = play("evil-rounds", "rounds-link", &host);
    assert_records_refused(&out, &r, 1, "work/rounds/1");
    assert_eq!(std::fs::read_to_string(host.join("dir/summary.md")).unwrap(), "ORIGINAL-SUMMARY-CANARY-33cc\n", "the host folder's file is as it was");
    assert_eq!(std::fs::read_dir(host.join("dir")).unwrap().count(), 1, "no record was written into the host folder");
    assert!(out.join("rounds/1/summary.json").is_file(), "the round itself was played and recorded in the match folder");
}

#[test]
fn a_linked_script_slot_does_not_overwrite_the_host_file() {
    let host = target("script-link");
    let (out, r) = play("evil-script", "script-link", &host);
    assert_records_refused(&out, &r, 2, "work/scripts/round-2.js");
    assert_eq!(std::fs::read_to_string(host.join("overwrite-me.txt")).unwrap(), "ORIGINAL-OVERWRITE-TARGET-CANARY-71aa\n", "the host file is as it was");
}

#[test]
fn a_linked_note_is_not_on_the_replay_page() {
    let host = target("note-link");
    let (out, r) = play("evil-note", "note-link", &host);
    assert_eq!(r["label"], "rated", "a link for a note is not a failure of the match: {r:#}");
    let (page, data) = battlebench::viewer::match_page(&out).unwrap();
    assert!(!page.contains("CANARY-NOTE-0d44") && !data.to_string().contains("CANARY-NOTE-0d44"), "the linked file's text is on the page");
    // side B's own note (a plain file) is still there
    // the page's entry 3 is round 2's first battle
    let b = &data["rounds"][3]["changes"][1];
    assert!(b["note"].as_str().is_some_and(|n| n.starts_with("Round 1")), "B's plain note shows: {b}");
    assert!(data["rounds"][3]["changes"][0]["note"].is_null(), "A's linked note shows nothing");
}

#[test]
fn normal_play_still_works() {
    let host = target("normal");
    let (out, r) = play("ok", "normal", &host);
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5);
    for side in ["A", "B"] {
        let w = out.join("sides").join(side).join("work");
        assert!(out.join("sides").join(side).join("handed-in/build.js").is_file());
        assert!(w.join("TASK.md").is_file() && w.join("TOOLS.md").is_file() && w.join("notes").is_dir());
        for k in 1..=5 {
            assert!(w.join(format!("scripts/round-{k}.js")).is_file(), "{side} scripts/round-{k}.js");
        }
        assert!(w.join("rounds/5/summary.md").is_file() && w.join("rounds/1/1/map.json").is_file() && w.join("rounds/1/3/map.json").is_file());
        assert!(std::fs::read_to_string(w.join("notes/round-1.md")).unwrap().starts_with("Round 1"));
    }
    assert!(out.join("pack/TASK.md").is_file());
    let (page, data) = battlebench::viewer::match_page(&out).unwrap();
    assert!(page.contains("Round 1:"), "the sides' notes reach the page");
    assert_eq!(data["rounds"].as_array().unwrap().len(), 15, "the page has an entry a battle");
    assert!(data["rounds"][3]["changes"][0]["note"].as_str().is_some_and(|n| n.starts_with("Round 1")));
}

#[test]
fn the_viewer_refuses_links_in_a_match_folder() {
    // the finished match of the previous test's kind, read from a copy that has a link where a record belongs
    let host = target("viewer-links");
    let (out, _) = play("ok", "viewer-links", &host);
    let (_, ok) = battlebench::viewer::match_page(&out).unwrap();
    std::fs::copy(out.join("rounds/1/2/replay.json"), host.join("replay-copy.json")).unwrap();
    std::fs::remove_file(out.join("rounds/1/2/replay.json")).unwrap();
    std::os::unix::fs::symlink(host.join("replay-copy.json"), out.join("rounds/1/2/replay.json")).unwrap();
    let e = battlebench::viewer::match_page(&out).unwrap_err();
    assert!(e.contains("rounds/1/2/replay.json") && e.contains("symbolic link"), "{e}");
    assert!(ok["rounds"].as_array().unwrap().len() == 15);
}

#[test]
fn the_lanes_host_write_refuses_links() {
    let Ok(o) = Command::new("node").args(["--test", "--test-timeout=60000"]).arg(repo().join("lanes/lib/test/hostfile.test.js")).output() else {
        eprintln!("no node: skipped");
        return;
    };
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

#[test]
fn the_diagnostics_and_the_season_read_a_match_folder_through_the_rule() {
    // review #14's rest: a path in result.json that leaves the folder, a linked script, a linked orders.csv and a link in
    // the matches folder. No box can make these (it writes only home/ and work/), but a match folder that was handed
    // around can have them.
    let host = target("diag-season");
    let root = host.parent().unwrap().join("matches");
    let dir = root.join("m1");
    std::fs::create_dir_all(dir.join("sides/A/phases/build")).unwrap();
    std::fs::create_dir_all(dir.join("rounds/1")).unwrap();
    let ten = "line\n".repeat(10);
    std::fs::write(host.join("outside.js"), &ten).unwrap();
    std::fs::write(dir.join("sides/A/in.js"), &ten).unwrap();
    std::os::unix::fs::symlink(host.join("outside.js"), dir.join("sides/A/linked.js")).unwrap();
    std::fs::write(host.join("orders.csv"), "tick,drive\n").unwrap();
    std::os::unix::fs::symlink(host.join("orders.csv"), dir.join("rounds/1/orders.csv")).unwrap();
    let res = serde_json::json!({
        "id": "m1", "ended": "2026-12-18T00:00:00Z", "label": "rated",
        "rounds": [{"round": 1, "west": "A", "east": "B"}],
        "sides": {"A": {"phases": [], "scripts": [
            {"round": 1, "script": "sides/A/in.js", "sha256": "1"},
            {"round": 2, "script": "../host/outside.js", "sha256": "2"},
            {"round": 3, "script": "sides/A/linked.js", "sha256": "3"},
        ]}},
    });
    std::fs::write(dir.join("result.json"), res.to_string()).unwrap();
    let side = battlebench::diag::side(&dir, &res, "A");
    assert_eq!(side.lines, [10, 0, 0], "only the script inside the folder is read");
    let running = battlebench::diag::side_running(&dir, &res, "A");
    assert_eq!(running.battles, 0, "a linked orders.csv is not read");
    // the matches folder: a link to a match (`latest`) is not a second match
    std::os::unix::fs::symlink(&dir, root.join("latest")).unwrap();
    assert_eq!(battlebench::season::match_dirs(&root), [dir.clone()]);
    // a linked result.json is not a match
    std::fs::create_dir_all(root.join("m2")).unwrap();
    std::os::unix::fs::symlink(dir.join("result.json"), root.join("m2/result.json")).unwrap();
    assert_eq!(battlebench::season::match_dirs(&root), [dir]);
}
