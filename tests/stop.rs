//! A stopped match leaves no lane running. A lane runs in a process group of its own, so
//! a signal to the runner never reached it: once a `kill -INT` to a match's runner left side B's lane (lane.js, its
//! proxy and bbn) running, re-parented to systemd, still able to spend the plan. Now SIGINT, SIGTERM or SIGHUP to the
//! runner cuts every lane as a void does, waits until each has exited, ends both arenas, and the folder says the match
//! was stopped: result.json's `stopped` (the signal, the time, the phase, each side's lane), the stat sheet and the
//! replay page. The runner exits 128 + the signal.
//! The stand-ins: side A exits on the cut but leaves a process in its group, side B ignores SIGINT (the group's SIGKILL
//! after `grace_s` ends it) and runs a box in the background. No model is called.
//! BB_STOP_EXE runs these tests against another build of the runner (BB_ROOT is this checkout), to show which check an
//! older runner fails.
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn exe() -> PathBuf {
    std::env::var_os("BB_STOP_EXE").map_or(PathBuf::from(env!("CARGO_BIN_EXE_battlebench")), PathBuf::from)
}

/// One match at a time.
static ONE: Mutex<()> = Mutex::new(());

/// The pids of the processes in process group `g`.
fn in_group(g: u32) -> Vec<u32> {
    let mut v = vec![];
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
        // pid (comm) state ppid pgrp …: comm may hold spaces, so split after its last ')'
        let rest = stat.rsplit_once(')').map(|r| r.1).unwrap_or("");
        if rest.split_whitespace().nth(2).and_then(|p| p.parse::<u32>().ok()) == Some(g) {
            v.push(pid);
        }
    }
    v
}

/// Every process of the match, wherever it runs: one whose command line or environment names the match folder (a
/// lane, its proxy, a box: BB_SIDE and the bwrap's binds name it), or whose cgroup is one of the arenas' scopes. Each
/// with its command line, for the failure message.
fn of_the_match(out: &Path, scopes: &[String]) -> Vec<String> {
    let me = std::process::id();
    // with its slash: stop-term is a prefix of stop-term-break
    let out = format!("{}/", out.display());
    let mut v = vec![];
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        if pid == me {
            continue;
        }
        let read = |f: &str| std::fs::read(e.path().join(f)).map(|b| String::from_utf8_lossy(&b).replace('\0', " ")).unwrap_or_default();
        let (cmd, env, cg) = (read("cmdline"), read("environ"), read("cgroup"));
        // a zombie has no command line; one of ours is reaped when the test ends
        if cmd.is_empty() {
            continue;
        }
        if cmd.contains(&out) || env.contains(&out) || scopes.iter().any(|s| cg.contains(s.as_str())) {
            v.push(format!("{pid}: {cmd}"));
        }
    }
    v
}

/// The lanes' pids (their process groups) from runner.log's "PHASE: lane started (launch n, pid N" lines of `phase`.
fn lane_groups(log: &str, phase: &str) -> Vec<u32> {
    log.lines()
        .filter(|l| l.contains(&format!(" {phase}: lane started (launch ")))
        .filter_map(|l| l.split_once("lane started (launch ")?.1.split_once(", pid ")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect()
}

/// The arenas' systemd scopes, from runner.log's "arena up (… "cgroup":"bb-arena-….scope"" lines.
fn arena_scopes(log: &str) -> Vec<String> {
    log.lines().filter_map(|l| Some(l.split_once("\"cgroup\":\"")?.1.split('"').next()?.to_string())).filter(|s| s.starts_with("bb-arena-")).collect()
}

/// Kills whatever a failed test left in the lanes' groups and the arenas' scopes (the stand-ins would sleep for 1000 s).
struct Sweep(Vec<u32>, Vec<String>);
impl Drop for Sweep {
    fn drop(&mut self) {
        for g in &self.0 {
            let _ = Command::new("kill").args(["-KILL", "--", &format!("-{g}")]).stderr(Stdio::null()).status();
        }
        for s in &self.1 {
            let _ = Command::new("systemctl").args(["--user", "kill", "--signal=KILL", s]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// Settings of the test's own: the example's, with views beside the match folder and no view_links (a page written
/// here never links into a web server's folder).
fn settings(out: &Path) -> PathBuf {
    let mut c: Value = serde_json::from_str(&std::fs::read_to_string(repo().join("config.example.json")).unwrap()).unwrap();
    let dir = out.with_extension("settings");
    std::fs::create_dir_all(&dir).unwrap();
    c["views"] = Value::String(dir.join("views").to_string_lossy().into());
    c["view_links"] = Value::Null;
    let f = dir.join("settings.json");
    std::fs::write(&f, serde_json::to_string_pretty(&c).unwrap()).unwrap();
    f
}

#[derive(Clone, Copy, PartialEq)]
enum When {
    Build,
    Break,
}

/// How the signal comes. `Runner`: `kill -SIG <runner>`. `HangUp`: a chat that started the
/// runner was restarted: the runner is a job of its own (a process group, with its arenas), the reader of its stdout
/// and stderr is gone, and the signal goes to the whole job.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Runner,
    HangUp,
}

fn stop_with(sig: &str, code: i32, when: When, how: How, name: &str) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let out = repo().join("target/test-match").join(name);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(out.with_extension("settings"));
    let config = settings(&out);
    let (a, b, phase) = match when {
        When::Build => ("test/standin:stop-leave", "test/standin:stop-deaf", "build"),
        When::Break => ("test/standin:stop-leave-b1", "test/standin:stop-deaf-b1", "break-1"),
    };
    let mut c = Command::new(exe());
    c.args(["match", "--a", a, "--b", b, "--deal", "test", "--out"]).arg(&out).env("BB_CONFIG", &config).env("BB_ROOT", repo()).env_remove("BB_HOOK");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if how == How::HangUp {
        // a job of its own, which says what it does on stderr (not quiet): writes fail once the reader is gone
        c.process_group(0).env_remove("BB_QUIET");
    } else {
        c.env("BB_QUIET", "1");
    }
    let mut runner = c.spawn().unwrap();
    let log = || std::fs::read_to_string(out.join("runner.log")).unwrap_or_default();
    // both lanes started and busy in the phase
    let t0 = Instant::now();
    while lane_groups(&log(), phase).len() < 2 {
        assert!(runner.try_wait().unwrap().is_none(), "the runner exited before both lanes started:\n{}", log());
        assert!(t0.elapsed() < Duration::from_secs(180), "the lanes didn't start:\n{}", log());
        std::thread::sleep(Duration::from_millis(100));
    }
    let groups = lane_groups(&log(), phase);
    let scopes = arena_scopes(&log());
    let _sweep = Sweep(groups.clone(), scopes.clone());
    assert_eq!(scopes.len(), 2, "both arenas run in a systemd scope (config.example.json's arena.caps):\n{}", log());
    std::thread::sleep(Duration::from_millis(1500));
    for &g in &groups {
        assert!(in_group(g).len() >= 2, "lane {g} runs with the process it leaves behind:\n{}", log());
    }
    // the check after the stop sees them now: side B's box and both arenas
    let now = of_the_match(&out, &scopes);
    assert!(now.iter().any(|p| p.contains("bwrap") && p.contains("sleep 1000")), "side B's box runs: {now:#?}");
    assert!(now.iter().filter(|p| p.contains("arena") && p.contains("--socket")).count() >= 2, "both arenas run: {now:#?}");
    let mut said = String::new();
    if how == How::HangUp {
        // the chat is gone: nobody reads the runner's output any more
        drop(runner.stdout.take());
        drop(runner.stderr.take());
    }
    let sent = Instant::now();
    let target = if how == How::HangUp { format!("-{}", runner.id()) } else { runner.id().to_string() };
    assert!(Command::new("kill").args([&format!("-{sig}"), "--", &target]).status().unwrap().success());
    // the deal's grace_s is 2 s: the deaf lane is killed then; the runner must not end before it has
    let st = loop {
        if let Some(st) = runner.try_wait().unwrap() {
            break st;
        }
        assert!(sent.elapsed() < Duration::from_secs(60), "the runner still runs 60 s after {sig}:\n{}", log());
        std::thread::sleep(Duration::from_millis(100));
    };
    let log = log();
    // no process of either lane is left, the one each left in its group included (the old runner left both)
    for &g in &groups {
        assert_eq!(in_group(g), Vec::<u32>::new(), "lane {g} left processes running after the stop:\n{log}");
    }
    // nothing of the match is left: no lane, proxy or box, and no process in either arena's scope. A box ends with its
    // bwrap (--die-with-parent), a moment after the group's SIGKILL: give it a second.
    let mut left = of_the_match(&out, &scopes);
    for _ in 0..10 {
        if left.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        left = of_the_match(&out, &scopes);
    }
    assert_eq!(left, Vec::<String>::new(), "processes of the match left after the stop:\n{log}");
    for s in &scopes {
        let o = Command::new("systemctl").args(["--user", "is-active", s]).output().unwrap();
        let state = String::from_utf8_lossy(&o.stdout).trim().to_string();
        assert!(state == "inactive" || state == "failed", "the arena scope {s} is {state} after the stop:\n{log}");
    }
    if how == How::Runner {
        let o = runner.wait_with_output().unwrap();
        said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(said.contains(&format!("stopped: {sig} to the runner")), "{said}");
    }
    // its own exit code: 128 + the signal, not 0 (a match that ran to its end, a void one too) nor 1 (a failed run)
    assert_eq!((st.code(), st.signal()), (Some(code), None), "a stopped match exits {code} after {sig}: {said}\n{log}");
    assert!(log.contains(&format!("{sig} to the runner: the match stops")), "{log}");
    assert!(log.contains(&format!("side A {phase}: lane exited 0 after the cut (stop)")), "{log}");
    assert!(log.contains("killed the lanes' process groups after 2 s"), "{log}");
    assert!(log.contains(&format!("side B {phase}: lane exited 128 after the cut (stop)")), "{log}");
    // the folder says it was stopped: result.json (void, not counted, where it was) and summary.md
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    assert_eq!(r["label"], "void", "{r:#}");
    assert_eq!(r["stopped"]["signal"], sig, "{r:#}");
    assert!(r["stopped"]["at"].as_str().is_some_and(|t| t.ends_with('Z')), "{r:#}");
    assert_eq!(r["stopped"]["phase"], phase, "{r:#}");
    assert_eq!(r["stopped"]["sides"], serde_json::json!({"A": "cut", "B": "cut"}), "{r:#}");
    assert!(r["error"].as_str().unwrap().starts_with(&format!("stopped: {sig}")), "{r:#}");
    assert_eq!(r["canary"], battlebench::record::CANARY);
    let played = if when == When::Break { 1 } else { 0 };
    assert_eq!(r["rounds"].as_array().map_or(0, Vec::len), played, "the rounds played before the stop stay on the record: {r:#}");
    // what the cut turns spent and how long they ran stays on the record (both lanes wrote a request, and ran for seconds):
    // the match's cost and the season's API credit are summed from the phases' rows
    for side in ["A", "B"] {
        let s = &r["sides"][side];
        let row = s["phases"].as_array().unwrap().last().cloned().unwrap_or_default();
        assert_eq!((row["phase"].as_str(), row["ended"].as_str(), row["turn"].as_str()), (Some(phase), Some("stopped"), Some("main")), "side {side}'s cut turn has its row: {s:#}");
        assert!(row["ledger"]["usd"].as_f64().unwrap_or(0.0) > 0.0 && row["time_s"].as_f64().unwrap_or(0.0) > 1.0, "side {side}'s row: {row:#}");
        let usd: f64 = s["phases"].as_array().unwrap().iter().map(|p| p["ledger"]["usd"].as_f64().unwrap_or(0.0)).sum();
        assert!(s["usd"].as_f64().unwrap_or(0.0) > 0.0 && (s["usd"].as_f64().unwrap() - usd).abs() < 1e-3, "side {side}'s cost counts the cut turn: {s:#}");
        assert!(s["time_s"].as_f64().unwrap_or(0.0) > 1.0, "side {side}'s time counts the cut turn: {s:#}");
    }
    let md = std::fs::read_to_string(out.join("summary.md")).unwrap();
    assert!(md.contains(&format!("{sig} to the runner. Every lane was cut and has exited")), "{md}");
    // the pages say it plainly: the runner's sheet, and the replay page `view` writes with the test's own settings
    let words = |what: &str, page: &str| {
        let at = r["stopped"]["at"].as_str().unwrap();
        let place = if when == When::Break { "in break 1." } else { "in the build." };
        for w in [">Stopped<".to_string(), format!("Stopped at {at} by {sig} to the runner, {place}"), "its lane was running and was cut".into()] {
            assert!(page.contains(&w), "the {what} doesn't say {w:?}");
        }
    };
    words("sheet", &std::fs::read_to_string(out.join("sheet.html")).expect("the sheet of a stopped match is made as a failed one's is"));
    let sheet: Value = serde_json::from_str(&std::fs::read_to_string(out.join("sheet.json")).unwrap()).unwrap();
    assert_eq!(sheet["stopped"], r["stopped"], "sheet.json");
    let views = out.with_extension("settings").join("views");
    let v = Command::new(exe()).arg("view").arg(&out).env("BB_CONFIG", &config).env("BB_ROOT", repo()).output().unwrap();
    assert!(v.status.success(), "view: {}", String::from_utf8_lossy(&v.stderr));
    let id = r["id"].as_str().unwrap();
    let page = std::fs::read_to_string(views.join(format!("{id}.html"))).unwrap();
    words("replay page", &page);
    assert!(page.contains(&format!("<b>Stopped.</b> at {} by {sig}", r["stopped"]["at"].as_str().unwrap())), "the replay page without scripts says it too");
}

#[test]
fn sigint_to_the_runner_cuts_every_lane_and_waits_for_it() {
    stop_with("SIGINT", 130, When::Build, How::Runner, "stop-int");
}

#[test]
fn sigterm_to_the_runner_cuts_every_lane_and_waits_for_it() {
    stop_with("SIGTERM", 143, When::Build, How::Runner, "stop-term");
}

/// A stop in a break, not only the build: round 1 stays on the record.
#[test]
fn sigterm_in_a_break_cuts_every_lane_and_keeps_the_round_played() {
    stop_with("SIGTERM", 143, When::Break, How::Runner, "stop-term-break");
}

/// A runner started from a chat died when the chat was restarted. The hang-up goes to the runner's whole
/// job and nobody reads its output any more; it still cuts every lane, waits, and writes the folder.
#[test]
fn a_hang_up_of_the_runners_job_cuts_every_lane_and_waits_for_it() {
    stop_with("SIGHUP", 129, When::Build, How::HangUp, "stop-hup");
}

/// The runner fails while one lane runs (the other side's launcher is not there: its turn can't start). Every exit from a
/// phase stops and reaps both lanes, an error as well as a stop: the one that was running is cut, and nothing of the match
/// is left running or spending. Its turn's row says what happened.
#[test]
fn a_runner_error_in_a_phase_cuts_the_lane_that_is_running() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let out = repo().join("target/test-match").join("error-cut");
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(out.with_extension("settings"));
    let config = settings(&out);
    let mut c = Command::new(exe());
    c.args(["match", "--a", "test/standin:stop-leave", "--b", "test/standin-broken:ok", "--deal", "test", "--out"]).arg(&out);
    c.env("BB_CONFIG", &config).env("BB_ROOT", repo()).env_remove("BB_HOOK").env("BB_QUIET", "1");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let o = c.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let log = std::fs::read_to_string(out.join("runner.log")).unwrap_or_default();
    let groups = lane_groups(&log, "build");
    let scopes = arena_scopes(&log);
    let _sweep = Sweep(groups.clone(), scopes.clone());
    assert_eq!(groups.len(), 1, "side A's lane started and side B's did not:\n{log}");
    assert_eq!((o.status.code(), o.status.signal()), (Some(1), None), "a failed run exits 1: {said}\n{log}");
    assert!(log.contains("the runner failed: lane ") && log.contains("no-such-launcher.sh"), "{log}");
    // the lane's group (its busy shell and the sleep it left) is gone, and so is everything else of the match
    let mut left = in_group(groups[0]);
    for _ in 0..10 {
        if left.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        left = in_group(groups[0]);
    }
    assert_eq!(left, Vec::<u32>::new(), "side A's lane still runs after the runner failed:\n{log}");
    let mut left = of_the_match(&out, &scopes);
    for _ in 0..10 {
        if left.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        left = of_the_match(&out, &scopes);
    }
    assert_eq!(left, Vec::<String>::new(), "processes of the match left after the runner failed:\n{log}");
    assert!(log.contains("side A build: cut (error): SIGINT to the lane") && log.contains("side A build: lane exited"), "{log}");
    // the cut turn has its row, ended by the error
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    assert_eq!(r["label"], "void", "{r:#}");
    assert!(r["stopped"].is_null(), "an error is not a stop: {r:#}");
    let rows = r["sides"]["A"]["phases"].as_array().unwrap();
    assert_eq!((rows.len(), rows[0]["phase"].as_str(), rows[0]["ended"].as_str()), (1, Some("build"), Some("runner-error")), "{rows:#?}");
    assert!(r["sides"]["B"]["phases"].as_array().unwrap().is_empty(), "side B's turn never launched: no row");
}

/// A house match to its last round, then a stop in that round's battles (Astra's 12-19 review, #2). `job`: the signal
/// goes to the runner's whole process group, the battle child included (a chat's restart); else to the runner alone.
/// Every lane is idle then (there are none): the rule is only that a stop that came before the match ended stops it.
fn stop_in_the_last_round(job: bool, name: &str) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let out = repo().join("target/test-match").join(name);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(out.with_extension("settings"));
    let config = settings(&out);
    let mut c = Command::new(exe());
    c.args(["match", "--a", "house:still", "--b", "house:wander", "--deal", "test", "--out"]).arg(&out);
    c.env("BB_CONFIG", &config).env("BB_ROOT", repo()).env_remove("BB_HOOK").env("BB_QUIET", "1");
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if job {
        c.process_group(0);
    }
    let mut runner = c.spawn().unwrap();
    let log = || std::fs::read_to_string(out.join("runner.log")).unwrap_or_default();
    // the first battle of round 5 is on the record: two more play (about a second each)
    let t0 = Instant::now();
    while !log().contains("round 5 battle 1:") {
        assert!(runner.try_wait().unwrap().is_none(), "the runner exited before round 5:\n{}", log());
        assert!(t0.elapsed() < Duration::from_secs(180), "round 5 didn't start:\n{}", log());
        std::thread::sleep(Duration::from_millis(10));
    }
    let target = if job { format!("-{}", runner.id()) } else { runner.id().to_string() };
    assert!(Command::new("kill").args(["-TERM", "--", &target]).status().unwrap().success());
    let t1 = Instant::now();
    let st = loop {
        if let Some(st) = runner.try_wait().unwrap() {
            break st;
        }
        assert!(t1.elapsed() < Duration::from_secs(60), "the runner still runs 60 s after SIGTERM:\n{}", log());
        std::thread::sleep(Duration::from_millis(50));
    };
    let log = log();
    assert!(!log.contains("round 5 battle 3:") || !job, "the whole job's signal cut battle 3:\n{log}");
    assert_eq!((st.code(), st.signal()), (Some(143), None), "a stop in the last round exits 143, not 0 (rated) or 1 (failed):\n{log}");
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    assert_eq!(r["label"], "void", "a match stopped in its last round is not rated: {r:#}");
    assert_eq!(r["stopped"]["signal"], "SIGTERM", "{r:#}");
    assert_eq!(r["stopped"]["phase"], "round-5", "{r:#}");
    assert!(r["error"].as_str().unwrap().starts_with("stopped: SIGTERM"), "{r:#}");
    // the round the stop cut is not on the record; one the stop only waited for is
    let played = r["rounds"].as_array().unwrap().len();
    assert_eq!(played, if job { 4 } else { 5 }, "{r:#}");
    assert!(out.join("sheet.html").is_file() && out.join("summary.md").is_file(), "the folder of a stopped match is complete");
}

#[test]
fn a_stop_in_the_last_round_is_a_stopped_match_not_a_rated_one() {
    stop_in_the_last_round(false, "stop-last-round");
}

#[test]
fn a_stop_that_also_kills_the_battle_child_is_a_stop_not_a_failed_battle() {
    stop_in_the_last_round(true, "stop-last-round-job");
}
