//! Two runs of the same match id at once (two checkouts' test suites do this) each get their own systemd scope for an
//! arena. With a name made from the id alone, the second run failed with "bb-arena-<id>-A.scope was already loaded".
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn two_matches_with_the_same_id_run_at_once() {
    if !Command::new("systemd-run").args(["--user", "--scope", "--quiet", "--collect", "--", "true"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
        eprintln!("no systemd user scopes here: skipped");
        return;
    }
    let base = repo().join("target/test-scope-names");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let start = |name: &str| {
        Command::new("nice")
            .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", "test/standin:ok", "--b", "test/standin:ok", "--deal", "test", "--id", "same-id", "--out"])
            .arg(base.join(name))
            .env("BB_QUIET", "1")
            .env("BB_CONFIG", repo().join("config.example.json"))
            .env_remove("BB_HOOK")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    // both start their arenas at about the same time
    let (mut one, mut two) = (start("one"), start("two"));
    let (s1, s2) = (one.wait().unwrap(), two.wait().unwrap());
    let result = |name: &str| -> Value { serde_json::from_str(&std::fs::read_to_string(base.join(name).join("result.json")).unwrap_or_else(|e| panic!("{name}: no result.json: {e}"))).unwrap() };
    for name in ["one", "two"] {
        let r = result(name);
        assert_eq!(r["label"], "rated", "{name}: {r:#}");
    }
    assert!(s1.success() && s2.success(), "{s1} {s2}");
    let cg = |name: &str| -> Value { serde_json::from_str::<Value>(&std::fs::read_to_string(base.join(name).join("match.json")).unwrap()).unwrap()["arena_caps"]["seen"]["A"]["cgroup"].clone() };
    assert!(cg("one").as_str().is_some_and(|c| c.starts_with("bb-arena-same-id-A-")), "{}", cg("one"));
    assert_ne!(cg("one"), cg("two"), "the two runs shared a scope");
}
