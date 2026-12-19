//! The model's box's caps (src/boxes.rs): every writable tmpfs has a size and the unsized ones are read-only, no file
//! can be bigger than the file cap, no core dump leaves the box, and its memory is capped in a systemd user scope of
//! its own, where a runaway program is killed and the box goes on. Without them a model could fill the host's disk or
//! RAM from its box (found in Build 2: `fallocate` of the whole free disk in one command).
use battlebench::boxes::{self, BoxCaps, ModelBox};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A side's folder with a box on the host's /usr, as the runner sets one up.
fn side(name: &str, caps: Option<BoxCaps>) -> PathBuf {
    let d = repo().join("target/test-box-caps").join(name);
    let _ = std::fs::remove_dir_all(&d);
    for sub in ["home", "work", "arena"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
    }
    boxes::write_min_etc(&d.join("etc")).unwrap();
    let b = ModelBox { side: d.clone(), system: PathBuf::new(), etc: d.join("etc"), arena_bin: PathBuf::from(env!("CARGO_BIN_EXE_battlebench")), caps: caps.clone().unwrap_or_default() };
    b.save().unwrap();
    if caps.is_none() {
        // an older box.json, without caps
        let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("box.json")).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("caps");
        std::fs::write(d.join("box.json"), v.to_string()).unwrap();
    }
    d
}

fn in_box(side: &Path, script: &str) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_battlebench")).arg("box").arg(side).args(["--", "/bin/bash", "-c", script]).stdin(Stdio::null()).output().unwrap();
    (o.status.code().unwrap_or(128), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn systemd_scopes() -> bool {
    Command::new("systemd-run").args(["--user", "--scope", "--quiet", "--collect", "--", "true"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

#[test]
fn the_box_has_sized_tmpfs_a_read_only_root_and_a_file_cap() {
    let caps = BoxCaps { memory_max: None, tmp_bytes: 32 << 20, file_bytes: 8 << 20 };
    let d = side("sizes", Some(caps));
    let (code, out) = in_box(
        &d,
        "for m in /tmp /dev/shm /run; do echo \"size $m $(df -B1 --output=size $m | tail -1 | tr -d ' ')\"; done
         for p in / /home /dev /dev/shm /run /tmp /work /home/model; do if touch $p/x 2>/dev/null; then echo \"rw $p\"; rm -f $p/x; else echo \"ro $p\"; fi; done
         echo hi > /dev/null && echo 'devnull ok'
         grep -E 'Max (file size|core file size)' /proc/self/limits | tr -s ' '
         head -c 10M /dev/zero > /work/big; echo \"over the file cap: $? $(stat -c %s /work/big)\"; rm -f /work/big
         for i in 1 2 3 4 5; do head -c 7M /dev/zero > /tmp/f$i || { echo \"tmp full at file $i\"; break; }; done",
    );
    assert_eq!(code, 0, "{out}");
    for want in [
        "size /tmp 33554432",
        "size /dev/shm 268435456",
        "size /run 16777216",
        "ro /\n",
        "ro /home\n",
        "ro /dev\n",
        "rw /dev/shm",
        "rw /run",
        "rw /tmp",
        "rw /work",
        "rw /home/model",
        "devnull ok",
        "Max file size 8388608 8388608 bytes",
        // 1 byte: the kernel makes no core at all, not even through the host's crash handler
        "Max core file size 1 1 bytes",
        // SIGXFSZ (128 + 25), and the file stops at the cap
        "over the file cap: 153 8388608",
        "tmp full at file 5",
    ] {
        assert!(out.contains(want), "{want:?} in:\n{out}");
    }
}

#[test]
fn a_box_json_without_caps_gets_the_default_sizes() {
    let d = side("old", None);
    let (code, out) = in_box(&d, "df -B1 --output=size /tmp | tail -1 | tr -d ' '; grep 'Max file size' /proc/self/limits | tr -s ' '");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("{}\n", boxes::TMP_BYTES)), "{out}");
    assert!(out.contains(&format!("Max file size {0} {0} bytes", boxes::DISK_BYTES)), "{out}");
}

#[test]
fn the_box_runs_in_a_memory_capped_scope_where_a_runaway_program_is_killed_and_the_box_goes_on() {
    if !systemd_scopes() {
        eprintln!("no systemd user scopes here: skipped");
        return;
    }
    let caps = BoxCaps { memory_max: Some("256M".into()), tmp_bytes: 32 << 20, file_bytes: 8 << 20 };
    let d = side("memory", Some(caps));
    // the scope, seen from the host while the box runs
    let mut child = Command::new(env!("CARGO_BIN_EXE_battlebench")).arg("box").arg(&d).args(["--", "sleep", "5"]).stdin(Stdio::null()).spawn().unwrap();
    let pid = child.id();
    let mut cg = String::new();
    for _ in 0..50 {
        cg = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        if cg.contains("bb-box-") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let path = cg.trim().rsplit("::").next().unwrap_or("").to_string();
    let name = path.rsplit('/').next().unwrap_or("");
    assert!(name.starts_with("bb-box-memory-") && name.ends_with(".scope"), "the box keeps its pid ({pid}) and is in its own scope: {cg:?}");
    let read = |f: &str| std::fs::read_to_string(format!("/sys/fs/cgroup{path}/{f}")).unwrap_or_default().trim().to_string();
    assert_eq!((read("memory.max"), read("memory.swap.max")), ("268435456".to_string(), "0".to_string()));
    let _ = child.kill();
    let _ = child.wait();
    // a program over the cap is killed (SIGKILL: 137), and the box's shell goes on
    let (code, out) = in_box(&d, "python3 -c 'b = bytearray(400 << 20); print(\"allocated\")'; echo \"the program: $?\"; echo 'the box goes on'");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("the program: 137") && out.contains("the box goes on") && !out.lines().any(|l| l == "allocated"), "{out}");
}
