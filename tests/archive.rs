//! The v1 environment archive (release/archive.sh): a public and a private part, each with SHA256SUMS, every house bot
//! in exactly one of them, and the same bytes on a second run. It needs the private sets (private/), so a copy
//! without them skips it.
use std::path::PathBuf;
use std::process::Command;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn run(cmd: &mut Command) -> (bool, String) {
    let o = cmd.output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

#[test]
fn the_archive_splits_public_and_private_with_sums() {
    let sets = repo().join("private");
    if !sets.join("seed").is_file() {
        eprintln!("no private sets in this copy (private/seed): skipped");
        return;
    }
    let mut ids = vec![];
    for k in 0..2 {
        let out = tmp(&format!("archive-{k}"));
        let (ok, log) = run(Command::new(repo().join("release/archive.sh")).arg(&out));
        assert!(ok, "{log}");
        for part in ["bb1-env-public", "bb1-env-private"] {
            let (ok, log) = run(Command::new("sha256sum").args(["-c", "--quiet", "SHA256SUMS"]).current_dir(out.join(part)));
            assert!(ok, "{part}: {log}");
            assert!(out.join(format!("{part}.tar.zst")).is_file());
        }
        let private = std::fs::read_to_string(out.join("bb1-env-private/SHA256SUMS")).unwrap();
        let public = std::fs::read_to_string(out.join("bb1-env-public/SHA256SUMS")).unwrap();
        assert!(private.contains("  private/seed\n") && private.contains("  private/maps/gauntlet.json\n"), "{private}");
        assert!(public.contains("  src/engine.rs\n") && public.contains("  pack/RULES.md\n") && public.contains("  prompts/"), "{public}");
        assert!(!public.contains("private/") && !public.contains("HANDOFF"), "{public}");
        for bot in ["still", "wander", "rush", "strafe", "sniper", "hunter"] {
            let f = format!("  js/house/{bot}.js\n");
            assert!(public.contains(&f) != private.contains(&f), "{bot}: in exactly one part");
        }
        ids.push(std::fs::read(out.join("SHA256SUMS")).unwrap());
    }
    assert_eq!(ids[0], ids[1], "two runs make the same archives");
}
