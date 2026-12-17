//! What a report counts: a retry's money once. The match folders are written by hand (no battles), so these tests are quick.
use std::path::{Path, PathBuf};

use battlebench::season;
use serde_json::{json, Value};

fn base(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-report-stats").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn house(bot: &str) -> Value {
    json!({"kind": "house", "bot": bot})
}

fn model(m: &str) -> Value {
    json!({"kind": "lane", "lane": "api-key/claude", "model": m, "effort": "high"})
}

/// A rated match folder: deal, pack, the sides' specs, each round's winner ("A", "B"), and phase rows for side A.
fn fake_match(dir: &Path, id: &str, deal: &str, test: bool, pack: &str, specs: [Value; 2], winners: &[&str], phases: Vec<Value>) -> PathBuf {
    let d = dir.join(id);
    std::fs::create_dir_all(&d).unwrap();
    let mut deal_json = json!({"name": deal});
    if test {
        deal_json["test"] = json!(true);
    }
    let m = json!({"id": id, "deal": deal_json, "versions": {"pack": pack}, "sides": {"A": specs[0], "B": specs[1]}});
    std::fs::write(d.join("match.json"), m.to_string()).unwrap();
    let rounds: Vec<Value> = winners.iter().enumerate().map(|(i, w)| json!({"round": i + 1, "winner": w})).collect();
    let (a, b) = (winners.iter().filter(|w| **w == "A").count(), winners.iter().filter(|w| **w == "B").count());
    let side = |spec: &Value, phases: Vec<Value>| {
        let house = spec["kind"] == "house";
        json!({"spec": spec, "label": if house { "house" } else { "completed" }, "usd": 1.0, "flags": [], "phases": phases, "scripts": []})
    };
    let r = json!({
        "id": id, "label": "rated", "score": {"A": a, "B": b}, "winner": if a > b { "A" } else if b > a { "B" } else { "draw" },
        "rounds": rounds, "ended": "2026-12-17T10:00:00Z", "sides": {"A": side(&specs[0], phases), "B": side(&specs[1], vec![])},
    });
    std::fs::write(d.join("result.json"), r.to_string()).unwrap();
    d
}

#[test]
fn a_retry_is_counted_once_in_the_phase_averages() {
    let dir = base("retry");
    let phases = vec![
        json!({"phase": "build", "turn": "main", "time_s": 10.0, "ledger": {"usd": 0.04}}),
        // The retry shares the build's ledger: 0.08 is the build's total, the main turn's 0.04 included.
        json!({"phase": "build", "turn": "retry", "time_s": 6.0, "ledger": {"usd": 0.08}}),
        json!({"phase": "break-1", "turn": "main", "time_s": 20.0, "ledger": {"usd": 0.50}}),
        json!({"phase": "break-2", "turn": "main", "time_s": 30.0, "ledger": {"usd": 0.10}}),
        json!({"phase": "break-2", "turn": "retry", "time_s": 10.0, "ledger": {"usd": 0.30}}),
    ];
    let m = fake_match(&dir, "m1", "bb1", false, "p1", [model("claude-x"), house("still")], &["A", "B", "A"], phases);
    let (cells, _) = season::count(&[m]).unwrap();
    let c = &cells["api-key/claude:claude-x:high"];
    assert_eq!(c.build_usd, vec![0.08], "one build, its total");
    assert_eq!(c.build_s, vec![16.0], "the build's two turns, added");
    assert_eq!(c.break_usd, vec![0.50, 0.30], "two breaks; break-2's total is its last row");
    assert_eq!(c.break_s, vec![20.0, 40.0]);
}
