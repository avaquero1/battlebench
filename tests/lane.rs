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
    // 21 proxy tests and the one-model test of each lane (the two plan lanes are private: skipped in a public copy)
    let passed: u32 = out.lines().find_map(|l| l.strip_prefix("ℹ pass ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    let private = root.join("lanes/plan/claude/lane.js").is_file();
    assert!(passed == if private { 24 } else { 22 } && out.contains("fail 0"), "{out}");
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

/// The runner starts a match only for a model that is in the lane's list and has a row in the price file ("no row, no
/// match"). Opus 5.6 and Sonnet 5.6 (2026-12-21) are in all three Claude lanes, priced as 5.5, with a context window.
#[test]
fn the_5_6_models_are_in_the_claude_lanes_prices_and_windows() {
    use battlebench::prices::{price_request, Prices};
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let json = |p: &str| serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(root.join(p)).unwrap()).unwrap();
    let prices = Prices::load(&root.join("prices/2026-12-21.json")).unwrap();
    let windows = json("lanes/context-windows.json");
    for lane in ["api-key/claude", "api-key/neutral-claude", "plan/claude"] {
        let f = format!("lanes/{lane}/lane.json");
        if !root.join(&f).is_file() {
            continue; // the public copy has no plan lanes
        }
        let l = json(&f);
        for m in ["claude-opus-5-6", "claude-sonnet-5-6"] {
            assert!(l["models"].as_array().unwrap().iter().any(|x| x == m), "{lane} lists {m}");
            if lane == "api-key/neutral-claude" {
                assert_eq!(l["effort_map"][m]["medium"], "medium", "{lane} maps effort for {m}");
            }
        }
    }
    for (m, input, output) in [("claude-opus-5-6", 4.0, 20.0), ("claude-sonnet-5-6", 2.0, 10.0)] {
        let row = prices.row(m).unwrap_or_else(|| panic!("a price row for {m}"));
        let tokens = serde_json::json!({"input": 1_000_000, "output": 1_000_000}).as_object().unwrap().clone();
        assert_eq!(price_request(row, &tokens).0, input + output, "{m}: 1M in and 1M out at list price");
        assert_eq!(windows["models"][m]["window"], 1_000_000, "{m} has a 1M window");
    }
    // the older rows are those of 2026-12-17, unchanged
    let old = Prices::load(&root.join("prices/2026-12-17.json")).unwrap();
    for m in ["claude-fable-5-2", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "gpt-6.3-astra", "MiniMax-M4"] {
        assert_eq!(prices.row(m), old.row(m), "{m}");
    }
}
