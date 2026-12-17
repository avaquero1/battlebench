//! The runner's wait for an arena's socket: it holds up for a slow start, and a start that never comes fails with the
//! reason (tests the real function with stand-in processes, so no arena or systemd is involved).
use battlebench::runner::wait_for_socket;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-arena-start").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sh(script: &str) -> std::process::Child {
    Command::new("sh").args(["-c", script]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

#[test]
fn a_slow_start_is_waited_for() {
    let d = scratch("slow");
    let sock = d.join("arena.sock");
    // an arena that takes 3 s to make its socket, as one does on a loaded machine; the old fixed wait was 20 s, this one only has to beat 3
    let mut c = sh(&format!("sleep 3; : > '{}'; sleep 30", sock.display()));
    let t = Instant::now();
    let r = wait_for_socket(&sock, &mut c, &d.join("arena.log"), Duration::from_secs(60));
    let _ = c.kill();
    let _ = c.wait();
    assert!(r.is_ok(), "{r:?}");
    assert!(t.elapsed() >= Duration::from_secs(3) && t.elapsed() < Duration::from_secs(30), "{:?}", t.elapsed());
}

#[test]
fn an_arena_that_exits_fails_at_once_with_its_log() {
    let d = scratch("exit");
    let log = d.join("arena.log");
    std::fs::write(&log, "starting\nbwrap: no such file: boom-canary\n").unwrap();
    let mut c = sh("exit 3");
    let t = Instant::now();
    let e = wait_for_socket(&d.join("arena.sock"), &mut c, &log, Duration::from_secs(60)).unwrap_err();
    let _ = c.wait();
    assert!(t.elapsed() < Duration::from_secs(5), "an exit is not waited out: {:?}", t.elapsed());
    assert!(e.contains("exited") && e.contains("3") && e.contains("boom-canary"), "{e}");
}

#[test]
fn an_arena_that_never_makes_its_socket_fails_with_the_time_and_the_load() {
    let d = scratch("never");
    let mut c = sh("sleep 60");
    let t = Instant::now();
    let e = wait_for_socket(&d.join("arena.sock"), &mut c, &d.join("arena.log"), Duration::from_secs(2)).unwrap_err();
    let _ = c.kill();
    let _ = c.wait();
    assert!(t.elapsed() >= Duration::from_secs(2) && t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert!(e.contains("no socket after 2 s") && e.contains("still running") && e.contains("load") && e.contains("its log is empty"), "{e}");
}
