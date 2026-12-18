//! The runner's wait for an arena's socket: it holds up for a slow start, and a start that never comes fails with the
//! reason, and a path that is there is not enough: only a socket that accepts (tests the real function with stand-in
//! processes, so no arena or systemd is involved).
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

/// A listener on `sock`, through the folder's descriptor: a match folder's socket path can be longer than the 107 bytes
/// a socket's path may have (the real arena binds a short path in its box).
fn bind(sock: &std::path::Path) -> std::os::unix::net::UnixListener {
    use std::os::unix::io::AsRawFd;
    let d = std::fs::File::open(sock.parent().unwrap()).unwrap();
    std::os::unix::net::UnixListener::bind(std::path::Path::new(&format!("/proc/self/fd/{}", d.as_raw_fd())).join(sock.file_name().unwrap())).unwrap()
}

/// A stand-in arena: a process that runs, and a listener on `sock` from `secs` on (a real socket that accepts).
fn listen_after(secs: u64, sock: &std::path::Path) -> std::process::Child {
    let sock = sock.to_path_buf();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(secs));
        let _l = bind(&sock);
        std::thread::sleep(Duration::from_secs(60));
    });
    sh("sleep 60")
}

#[test]
fn a_slow_start_is_waited_for() {
    // a folder whose socket path is past the 107 bytes a socket's path may have, as a match folder's can be
    let d = scratch(&format!("slow-{}", "x".repeat(110)));
    assert!(d.join("arena.sock").as_os_str().len() > 108);
    let sock = d.join("arena.sock");
    // an arena that takes 3 s to make its socket, as one does on a loaded machine; the old fixed wait was 20 s, this one only has to beat 3
    let mut c = listen_after(3, &sock);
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

#[test]
fn a_file_or_an_old_socket_at_the_path_is_not_an_arena() {
    let d = scratch("stale");
    let sock = d.join("arena.sock");
    // a plain file where the socket goes, and then a socket that nothing listens on (an arena that died): both wait
    std::fs::write(&sock, "").unwrap();
    let mut c = sh("sleep 60");
    let e = wait_for_socket(&sock, &mut c, &d.join("arena.log"), Duration::from_secs(1)).unwrap_err();
    assert!(e.contains("no socket after 1 s"), "{e}");
    std::fs::remove_file(&sock).unwrap();
    drop(bind(&sock));
    assert!(sock.exists(), "the old socket file stays after its listener is gone");
    let e = wait_for_socket(&sock, &mut c, &d.join("arena.log"), Duration::from_secs(1)).unwrap_err();
    let _ = c.kill();
    let _ = c.wait();
    assert!(e.contains("no socket after 1 s"), "{e}");
    // the real arena then takes the path over (it removes the old one and binds): that is waited for
    std::fs::remove_file(&sock).unwrap();
    let mut c = listen_after(1, &sock);
    let r = wait_for_socket(&sock, &mut c, &d.join("arena.log"), Duration::from_secs(20));
    let _ = c.kill();
    let _ = c.wait();
    assert!(r.is_ok(), "{r:?}");
}
