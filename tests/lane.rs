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
    assert!(passed == if private { 20 } else { 18 } && out.contains("fail 0"), "{out}");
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
