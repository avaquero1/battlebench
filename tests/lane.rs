//! The lanes' proxy tests (lanes/lib/test/proxy.test.js: provider-side tools, the money limit, token counts, the
//! secret from a file or an environment variable and never in a file) and the Responses proxy's and the Codex box
//! config's (lanes/lib/test/responses.test.js), run under cargo test. Skipped without node.
#[test]
fn the_lane_proxy_tests_pass() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Ok(o) = std::process::Command::new("node").args(["--test", "--test-timeout=120000"]).arg(root.join("lanes/lib/test/proxy.test.js")).output() else {
        eprintln!("no node: skipped");
        return;
    };
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    // 16 proxy tests and the one-model test of each lane (the two plan lanes are private: skipped in a public copy)
    let passed: u32 = out.lines().find_map(|l| l.strip_prefix("ℹ pass ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    let private = root.join("lanes/plan/claude/lane.js").is_file();
    assert!(passed == if private { 23 } else { 21 } && out.contains("fail 0"), "{out}");
}

#[test]
fn the_responses_proxy_and_box_config_tests_pass() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Ok(o) = std::process::Command::new("node").args(["--test", "--test-timeout=120000"]).arg(root.join("lanes/lib/test/responses.test.js")).output() else {
        eprintln!("no node: skipped");
        return;
    };
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    assert!(out.contains("pass 14") && out.contains("fail 0"), "{out}");
}

/// A string the proxy cuts to 200 characters, with an emoji across the cut, or a lone half of a pair in it, must leave a
/// ledger line the Rust reader takes: serde_json refuses an escaped lone surrogate, and `sum_ledger` skips such a line
/// (a "blocked tool" note would vanish). The ledger is written by the proxy in the node test (fakes only), read here.
#[test]
fn a_ledger_line_cut_at_an_emoji_is_read_whole() {
    use battlebench::prices::{sum_ledger, Prices};
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tmp = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emoji-ledger");
    let _ = std::fs::remove_dir_all(&tmp);
    let Ok(o) = std::process::Command::new("node")
        .args(["--test", "--test-timeout=120000", "--test-name-pattern=never splits a surrogate pair"])
        .arg(root.join("lanes/lib/test/proxy.test.js"))
        .env("BB_TEST_TMP", &tmp)
        .output()
    else {
        eprintln!("no node: skipped");
        return;
    };
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(tmp.join("proxy/p-emoji/proxy/ledger.jsonl")).expect("the proxy's ledger");
    let prices = Prices::load(&root.join("prices/2026-12-13.json")).unwrap();
    let s = sum_ledger(&text, &prices, None);
    let written = text.lines().count() as u64;
    assert_eq!(written, 4, "{text}");
    assert_eq!(s.lines, written, "the reader skipped {} of the proxy's lines", written - s.lines);
    assert_eq!(s.blocked.len(), 3, "{:?}", s.blocked);
    assert!(s.blocked[0].contains(&"a".repeat(190)) && s.blocked[0].ends_with(" chars]"), "{}", s.blocked[0]);
}
