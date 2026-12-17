//! The lanes' proxy tests (lanes/lib/test/proxy.test.js: provider-side tools, the money limit, token counts, the
//! secret from a file or an environment variable and never in a file), run under cargo test. Skipped without node.
#[test]
fn the_lane_proxy_tests_pass() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Ok(o) = std::process::Command::new("node").args(["--test", "--test-timeout=120000"]).arg(root.join("lanes/lib/test/proxy.test.js")).output() else {
        eprintln!("no node: skipped");
        return;
    };
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    assert!(out.contains("pass 6") && out.contains("fail 0"), "{out}");
}
