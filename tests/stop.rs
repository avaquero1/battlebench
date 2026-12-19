//! A stopped match leaves no lane running (cycles.md, Stabilize 2 item 7a). A lane runs in a process group of its own, so
//! a signal to the runner never reached it: on 12-18 a `kill -INT` to a match's runner left side B's lane (lane.js, its
//! proxy and bbn) running, re-parented to systemd, still able to spend the plan. Now SIGINT, SIGTERM or SIGHUP to the
//! runner cuts every lane as a void does, waits until each has exited, and the folder says the match was stopped.
//! The stand-ins: side A exits on the cut but leaves a process in its group, side B ignores SIGINT (the group's SIGKILL
//! after `grace_s` ends it). No model is called.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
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

/// The lanes' pids (their process groups) from runner.log's "lane started (launch n, pid N" lines.
fn lane_groups(log: &str) -> Vec<u32> {
    log.lines()
        .filter_map(|l| l.split_once("lane started (launch ")?.1.split_once(", pid ")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect()
}

/// Kills whatever a failed test left in the lanes' groups (the stand-ins would sleep for 1000 s).
struct Sweep(Vec<u32>);
impl Drop for Sweep {
    fn drop(&mut self) {
        for g in &self.0 {
            let _ = Command::new("kill").args(["-KILL", "--", &format!("-{g}")]).stderr(Stdio::null()).status();
        }
    }
}

fn stop_with(sig: &str, name: &str) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let out = repo().join("target/test-match").join(name);
    let _ = std::fs::remove_dir_all(&out);
    let mut runner = Command::new(env!("CARGO_BIN_EXE_battlebench"))
        .args(["match", "--a", "test/standin:stop-leave", "--b", "test/standin:stop-deaf", "--deal", "test", "--out"])
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", repo().join("config.example.json"))
        .env_remove("BB_HOOK")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let log = || std::fs::read_to_string(out.join("runner.log")).unwrap_or_default();
    // both lanes started and busy in the build
    let t0 = Instant::now();
    while lane_groups(&log()).len() < 2 {
        assert!(runner.try_wait().unwrap().is_none(), "the runner exited before both lanes started:\n{}", log());
        assert!(t0.elapsed() < Duration::from_secs(180), "the lanes didn't start:\n{}", log());
        std::thread::sleep(Duration::from_millis(100));
    }
    let groups = lane_groups(&log());
    let _sweep = Sweep(groups.clone());
    std::thread::sleep(Duration::from_millis(1500));
    for &g in &groups {
        assert!(in_group(g).len() >= 2, "lane {g} runs with the process it leaves behind:\n{}", log());
    }
    let sent = Instant::now();
    assert!(Command::new("kill").args([&format!("-{sig}"), &runner.id().to_string()]).status().unwrap().success());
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
    let o = runner.wait_with_output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(!st.success(), "a stopped match is not a success: {said}");
    assert!(said.contains(&format!("stopped: {sig} to the runner")), "{said}");
    assert!(log.contains(&format!("{sig} to the runner: the match stops")), "{log}");
    assert!(log.contains("side A build: lane exited 0 after the cut (stop)"), "{log}");
    assert!(log.contains("killed the lanes' process groups after 2 s"), "{log}");
    assert!(log.contains("side B build: lane exited 128 after the cut (stop)"), "{log}");
    // the folder says it was stopped: result.json (void, not counted) and summary.md
    let r: Value = serde_json::from_str(&std::fs::read_to_string(out.join("result.json")).unwrap()).unwrap();
    assert_eq!(r["label"], "void", "{r:#}");
    assert_eq!(r["stopped"]["signal"], sig, "{r:#}");
    assert!(r["error"].as_str().unwrap().starts_with(&format!("stopped: {sig}")), "{r:#}");
    assert_eq!(r["canary"], battlebench::record::CANARY);
    let md = std::fs::read_to_string(out.join("summary.md")).unwrap();
    assert!(md.contains(&format!("{sig} to the runner. Every lane was cut and has exited")), "{md}");
    assert!(Path::new(&out.join("sheet.html")).exists(), "the sheet of a stopped match is made as a failed one's is");
}

#[test]
fn sigint_to_the_runner_cuts_every_lane_and_waits_for_it() {
    stop_with("SIGINT", "stop-int");
}

#[test]
fn sigterm_to_the_runner_cuts_every_lane_and_waits_for_it() {
    stop_with("SIGTERM", "stop-term");
}
