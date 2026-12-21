//! The match runner, with the scripted stand-in lane (lanes/test/standin) on both sides: one
//! command plays a whole match (build, five rounds, four breaks), with a load-check retry, a stall, a void that is
//! resumed, a money and a time limit, a pause and resume, and a script that fails the check twice (the previous one
//! plays). Each side's records hold only what design 4.4 gives it. Each arena runs capped. No model is called.
use std::path::{Path, PathBuf};
use std::process::Command;

use std::sync::Mutex;

use serde_json::{json, Value};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out)
        } else {
            out.push(p)
        }
    }
}

fn json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

fn play(a: &str, b: &str, name: &str) -> (PathBuf, Value) {
    play_deal(a, b, name, "test")
}

/// One match at a time (the machine's rule: at most 3 battle processes at once).
static ONE: Mutex<()> = Mutex::new(());

fn play_deal(a: &str, b: &str, name: &str, deal: &str) -> (PathBuf, Value) {
    play_with(a, b, name, deal, &repo().join("config.example.json"))
}

/// The example settings with a side's disk cap of 64 MiB (`box.disk_bytes`), for the disk tests.
fn small_disk_config(name: &str) -> PathBuf {
    let mut v = json(&repo().join("config.example.json"));
    v["box"]["disk_bytes"] = json!(64 << 20);
    let p = repo().join("target/test-match").join(format!("{name}-config.json"));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

fn play_with(a: &str, b: &str, name: &str, deal: &str, config: &Path) -> (PathBuf, Value) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let out = repo().join("target/test-match").join(name);
    let _ = std::fs::remove_dir_all(&out);
    let o = Command::new("nice")
        .args(["-n", "19", env!("CARGO_BIN_EXE_battlebench"), "match", "--a", a, "--b", b, "--deal", deal, "--out"])
        .arg(&out)
        .env("BB_QUIET", "1")
        .env("BB_CONFIG", config)
        .env_remove("BB_HOOK")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let r = json(&out.join("result.json"));
    (out, r)
}

/// A box whose system has bash and no node: the settings' workbench is a folder with `usr/bin/bash` only.
#[test]
fn a_box_without_node_refuses_a_model_match_before_any_side_is_played() {
    let dir = repo().join("target/test-match/no-node");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("image/usr/bin")).unwrap();
    std::fs::write(dir.join("image/usr/bin/bash"), "").unwrap();
    let mut cfg = json(&repo().join("config.example.json"));
    cfg["workbench"] = json!(dir.join("image"));
    std::fs::write(dir.join("config.json"), cfg.to_string()).unwrap();
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // every lane that is not a test lane starts node in the box (its bridge, and bbn): the three kinds of real lane
    for lane in ["api-key/neutral-claude:claude-opus-5-5", "api-key/claude:claude-opus-5-5", "api-key/codex:gpt-6.2-sol"] {
        if !repo().join("lanes").join(lane.split(':').next().unwrap()).is_dir() {
            continue;
        }
        let out = dir.join(lane.replace(['/', ':'], "-"));
        let o = Command::new(env!("CARGO_BIN_EXE_battlebench"))
            .args(["match", "--a", &format!("{lane}:medium"), "--b", "house:still", "--deal", "test", "--out"])
            .arg(&out)
            .env("BB_QUIET", "1")
            .env("BB_CONFIG", dir.join("config.json"))
            .env_remove("BB_HOOK")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(!o.status.success(), "{lane}: {said}");
        assert!(said.contains("side A's box has no node") && said.contains("the operator's setup, not the model's play"), "{lane}: {said}");
        assert!(!out.exists(), "{lane}: no folder was made, nothing was set up or rated");
    }
}

#[test]
fn a_whole_match_with_stand_ins_on_both_sides() {
    let (out, r) = play("test/standin:plan-a", "test/standin:plan-b", "whole");
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!(r["canary"], battlebench::record::CANARY, "result.json carries the canary");
    // match.json says which engine, guest and house bots played, so a rerun can tell whether it has the same ones
    let v = &json(&out.join("match.json"))["versions"];
    for (k, now) in [("engine_sha256", battlebench::versions::engine_sha256().to_string()), ("guest_sha256", battlebench::sandbox::guest_sha256().to_string()), ("house_sha256", battlebench::versions::house_sha256())] {
        assert_eq!(v[k], now.as_str(), "versions.{k}");
        assert_eq!(now.len(), 64);
    }
    assert_eq!(json(&out.join("rounds/1/summary.json"))["canary"], battlebench::record::CANARY);
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5, "all five rounds are played");
    let west: Vec<&str> = r["rounds"].as_array().unwrap().iter().map(|x| x["west"].as_str().unwrap()).collect();
    assert_eq!(west, ["A", "B", "A", "B", "A"], "sides swap every round");
    // three battles a round on one map, all played; the round goes to more battle points (a win 1, a draw ½)
    for (k, rd) in r["rounds"].as_array().unwrap().iter().enumerate() {
        let k = k + 1;
        let bs = rd["battles"].as_array().unwrap();
        assert_eq!(bs.len(), 3, "round {k}: three battles");
        let pts = |s: &str| bs.iter().map(|b| if b["winner"] == s { 2 } else if b["winner"].is_null() { 1 } else { 0 }).sum::<u32>();
        let want = if pts("A") > pts("B") { "A" } else if pts("B") > pts("A") { "B" } else { "draw" };
        assert_eq!(rd["winner"].as_str().unwrap_or("draw"), want, "round {k}: {rd}");
        assert_eq!(rd["points"]["A"], battlebench::runner::halves(pts("A")).as_str(), "{rd}");
        let round = json(&out.join(format!("rounds/{k}/summary.json")));
        assert_eq!((round["format"].as_str(), round["canary"].as_str()), (Some("bb1-round/1"), Some(battlebench::record::CANARY)));
        let maps: Vec<String> = (1..=3).map(|b| std::fs::read_to_string(out.join(format!("rounds/{k}/{b}/map.json"))).unwrap()).collect();
        assert!(maps[0] == maps[1] && maps[1] == maps[2], "round {k}: one map for its battles");
        let seeds: std::collections::BTreeSet<u64> = (1..=3).map(|b| json(&out.join(format!("rounds/{k}/{b}/summary.json")))["seed"].as_u64().unwrap()).collect();
        assert_eq!(seeds.len(), 3, "round {k}: each battle has its own seed");
    }
    // the whole folder replays: each round's three battles and its own files, then the match's facts,
    // which here include the hand-ins of both sides and the scripts their breaks changed
    let (ok, said) = replay_cmd(&out);
    assert!(ok && said.matches("identical: ").count() == 20 && said.contains("match: agrees: "), "{said}");
    let phases = |s: &str| r["sides"][s]["phases"].as_array().unwrap().clone();
    let row = |s: &str, ph: &str, turn: &str| phases(s).into_iter().find(|p| p["phase"] == ph && p["turn"] == turn).unwrap_or_else(|| panic!("{s} {ph} {turn}"));
    // A: build fails the check, the retry passes
    assert_eq!(row("A", "build", "main")["check"]["ok"], false);
    assert_eq!(row("A", "build", "retry")["check"]["ok"], true);
    // A: a stall, a void resumed once, the money limit, a break that fails twice
    assert_eq!(row("A", "break-1", "main")["ended"], "stall");
    let v = row("A", "break-2", "main");
    assert_eq!((v["ended"].as_str(), v["voids"].as_u64(), v["launches"].as_u64()), (Some("turn-ended"), Some(1), Some(2)));
    assert_eq!(row("A", "break-3", "main")["ended"], "money");
    assert_eq!(row("A", "break-4", "retry")["check"]["ok"], false);
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-3: money") && flags.contains("break-4: kept the previous script"), "{flags}");
    let round5 = r["sides"]["A"]["scripts"].as_array().unwrap().iter().find(|s| s["round"] == 5).unwrap()["script"].as_str().unwrap().to_string();
    assert!(round5.ends_with("break-3.js"), "round 5 played the previous script: {round5}");
    // B: the time limit, a refusal in a break (its old script plays). Pauses: a_pause_stops_both_sides_clocks.
    assert_eq!(row("B", "break-1", "main")["ended"], "time");
    // a limit is a threshold, and a phase says how far past it ended: A's money limit and B's time limit were passed,
    // a turn that ended on its own was not
    let (m, t) = (row("A", "break-3", "main"), row("B", "break-1", "main"));
    let (spent, limit) = (m["ledger"]["usd"].as_f64().unwrap(), m["money_limit_usd"].as_f64().unwrap());
    assert!(spent >= limit && (m["over"]["usd"].as_f64().unwrap() - (spent - limit)).abs() < 1e-3, "{m:#}");
    let (used, limit) = (t["time_s"].as_f64().unwrap(), t["time_limit_s"].as_f64().unwrap());
    assert!(used >= limit && (t["over"]["time_s"].as_f64().unwrap() - (used - limit)).abs() < 0.11, "{t:#}");
    assert_eq!(row("A", "break-2", "main")["over"], serde_json::json!({"time_s": 0.0, "usd": 0.0}));
    // the break message is the fixed text with the facts filled in
    let prompt = std::fs::read_to_string(out.join("sides/A/phases/break-1/prompt-1.txt")).unwrap();
    assert!(prompt.starts_with("Round 1 is over: ") && prompt.contains("Round 2 is on a new map, and you start east."), "{prompt}");
    assert!(prompt.contains(" on points, ") && prompt.contains(" Battle 1: ") && prompt.contains(" Battle 3: "), "{prompt}");
    // each side's records: its own view, the map seed nulled, its own script as scripts/round-k.js, no house code
    let house: Vec<String> = std::fs::read_dir(repo().join("js/house")).unwrap().flat_map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap().lines().map(|l| l.trim().to_string()).filter(|l| l.len() >= 24).collect::<Vec<_>>()).collect();
    for s in ["A", "B"] {
        let work = out.join("sides").join(s).join("work");
        for k in 1..=5 {
            let side = if (k % 2 == 1) == (s == "A") { "west" } else { "east" };
            for b in 1..=3 {
                let m = json(&work.join(format!("rounds/{k}/{b}/map.json")));
                assert!(m["seed"].is_null(), "{s} round {k}: the map seed is secret");
                let bs = json(&work.join(format!("rounds/{k}/{b}/summary.json")));
                assert_eq!((bs["pov"].as_str(), bs["battle"].as_u64(), bs["battles"].as_u64()), (Some(side), Some(b), Some(3)));
                let md = std::fs::read_to_string(work.join(format!("rounds/{k}/{b}/summary.md"))).unwrap();
                assert!(md.starts_with(&format!("Round {k}, battle {b}: ")) && md.contains(&format!("Battle {b} of 3 of this round; the round's result is in ../summary.md.")), "{md}");
                assert!(!md.contains("Match: "), "the score is the round's: {md}");
            }
            let round = json(&work.join(format!("rounds/{k}/summary.json")));
            assert_eq!((round["side"].as_str(), round["battles"].as_array().map(Vec::len)), (Some(side), Some(3)), "{round}");
            assert!(round["result"]["winner"].is_null() || round["result"]["winner"] == "me" || round["result"]["winner"] == "enemy", "{round}");
            assert!(!round.to_string().contains("seed"), "no battle seeds in a side's round summary: {round}");
            assert!(work.join(format!("scripts/round-{k}.js")).is_file());
        }
        assert!(!work.join("rounds/1/1/scripts").exists(), "no scripts in a side's round record");
        // summary.md speaks to the side ("you", "the enemy"), with the score after the round and the next round's side
        let mut won = 0;
        for k in 1..=5usize {
            let rd = &r["rounds"][k - 1];
            won += u32::from(rd["winner"] == s);
            let lost = u32::try_from(k).unwrap() - won - (1..=k).filter(|&j| r["rounds"][j - 1]["winner"].is_null()).count() as u32;
            // the round's summary.md: the round on points, a line a battle, the match score after it, the next side
            let md = std::fs::read_to_string(work.join(format!("rounds/{k}/summary.md"))).unwrap();
            let lines: Vec<&str> = md.lines().filter(|l| !l.is_empty()).collect();
            assert_eq!(lines.len(), 7, "{md}");
            let first = if rd["winner"] == s { "you won it on points" } else if rd["winner"].is_null() { "a draw on points" } else { "you lost it on points" };
            assert!(lines[0] == format!("# Round {k}: 3 battles on one map") && lines[1].starts_with(&format!("Round {k}: {first}")), "{md}");
            for b in 1..=3 {
                assert!(lines[1 + b].starts_with(&format!("Battle {b}: you ")) || lines[1 + b].starts_with(&format!("Battle {b}: a draw")), "{md}");
            }
            let next = if k == 5 { "That was the last round.".to_string() } else { format!("Round {}: you start {}.", k + 1, if (k % 2 == 1) == (s == "A") { "east" } else { "west" }) };
            assert_eq!(lines[5], format!("Match: you {won}, the enemy {lost}. {next}"), "{md}");
            assert!(!md.split(|c: char| !c.is_alphabetic()).any(|w| w == "me") && !md.contains("before this round"), "{md}");
        }
        let mut fs = vec![];
        files(&work, &mut fs);
        for f in fs {
            let t = std::fs::read_to_string(&f).unwrap_or_default();
            assert!(!house.iter().any(|l| t.contains(l.as_str())), "house code in {}", f.display());
            for seed in json(&out.join("match.json"))["maps"].as_array().unwrap() {
                assert!(!t.contains(&seed.to_string()), "a map seed in {}", f.display());
            }
        }
    }
    // the arenas ran capped (design 2.7), where the user manager can make scopes
    let caps = &json(&out.join("match.json"))["arena_caps"];
    if caps["how"] == "systemd" {
        for s in ["A", "B"] {
            assert_eq!(caps["seen"][s]["cpu.max"], "400000 100000", "{caps}");
            assert_eq!(caps["seen"][s]["memory.max"], "4294967296", "{caps}");
        }
    }
    // what it ran on (a workbench image or the host's /usr, with or without tsc, caps or none) is in both records, and
    // a side's TOOLS.md promises `tsc` only when the box has it
    let env = &json(&out.join("match.json"))["environment"];
    assert_eq!(&r["environment"], env, "result.json says what the match ran on");
    assert_eq!(env["arena_caps"], caps["how"], "{env}");
    let words = env["words"].as_str().unwrap();
    assert!(words.contains(if env["tsc"] == true { "· tsc ·" } else { "· no tsc ·" }), "{words}");
    assert!(words.contains(if caps["how"] == "systemd" { "arena caps systemd" } else { "no arena caps" }), "{words}");
    assert!(env["image"].is_string() == words.starts_with("workbench image"), "{words}");
    for s in ["A", "B"] {
        let tools = std::fs::read_to_string(out.join("sides").join(s).join("work/TOOLS.md")).unwrap();
        assert_eq!(tools.contains("- `tsc`"), env["tsc"] == true, "TOOLS.md and the box's tsc ({words})");
    }
}

#[test]
fn a_side_without_a_playable_script_is_labelled_and_the_match_unrated() {
    for (plan, label) in [("no-script", "no-script"), ("refuse", "refused"), ("stall", "stalled")] {
        let (_, r) = play(&format!("test/standin:{plan}"), "house:still", plan);
        assert_eq!(r["sides"]["A"]["label"], label, "{r:#}");
        assert_eq!(r["label"], "unrated");
        assert!(r["rounds"].as_array().unwrap().is_empty());
    }
}

#[test]
fn a_request_without_token_counts_flags_the_sides_cost_as_a_lower_bound() {
    let (_, r) = play("test/standin:no-usage", "house:still", "no-usage");
    let a = &r["sides"]["A"];
    assert_eq!(a["no_usage"], 1, "{r:#}");
    assert!(a["flags"].to_string().contains("1 request without token counts: the cost is a lower bound"), "{r:#}");
    assert_eq!(a["phases"][0]["ledger"]["no_usage"], 1, "{r:#}");
    assert_eq!(r["sides"]["B"]["no_usage"], 0, "{r:#}");
    // the proxy's estimate of the cut stream (2000 in, 1000 out at test_price $10/$50 a million): $0.07, beside the counted cost
    assert_eq!(a["estimate_usd"], 0.07, "{r:#}");
    assert!(a["flags"].to_string().contains("1 request cut short: about $0.0700 more than counted, by the proxy's estimate"), "{r:#}");
    assert_eq!(r["sides"]["B"]["estimate_usd"], 0.0, "{r:#}");
}

#[test]
fn a_cut_streams_estimate_counts_for_the_money_limit() {
    // the estimate alone ($2) passes the build's $1: the runner cuts the turn for money, though the counted cost is $0.04
    let (_, r) = play("test/standin:estimated", "house:still", "estimated");
    let a = &r["sides"]["A"];
    let main = a["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "build" && p["turn"] == "main").unwrap();
    assert_eq!(main["ended"], "money", "{r:#}");
    let l = &main["ledger"];
    assert!(l["usd"].as_f64().unwrap() < 1.0 && l["estimate_usd"].as_f64().unwrap() >= 2.0, "{l:#}");
    assert!(main["over"]["usd"].as_f64().unwrap() >= 1.0, "how far past the limit counts the estimate: {main:#}");
}

#[test]
fn a_side_that_built_a_script_is_not_voided_by_the_other_side_failing() {
    // Both sides are models (not a house bot, which already has a label): A has no playable script, B built a good one.
    // B did its part, so B is `completed` and the match is `unrated` because of A. It is not `void`, which would hide
    // A's failure as an infrastructure fault. Each failure once, and one with the failing side in slot B
    for (plan, label, a_fails) in [("no-script", "no-script", true), ("refuse", "refused", true), ("stall", "stalled", false)] {
        let (a, b) = (format!("test/standin:{plan}"), "test/standin:ok".to_string());
        let (a, b) = if a_fails { (a, b) } else { (b, a) };
        let (_, r) = play(&a, &b, &format!("one-fails-{plan}-{a_fails}"));
        let (failed, kept) = if a_fails { ("A", "B") } else { ("B", "A") };
        assert_eq!(r["sides"][failed]["label"], label, "{r:#}");
        assert_eq!(r["sides"][failed]["failed"], true, "{r:#}");
        assert_eq!(r["sides"][kept]["label"], "completed", "{r:#}");
        assert_eq!(r["sides"][kept]["failed"], false, "{r:#}");
        assert_eq!(r["label"], "unrated", "{r:#}");
        assert!(r["rounds"].as_array().unwrap().is_empty());
        let flags = r["sides"][kept]["flags"].to_string();
        assert!(flags.contains("not played"), "{flags}");
    }
}

#[test]
fn a_break_that_fails_on_our_side_past_its_resumes_voids_the_match_and_keeps_its_rounds() {
    // Review #1, design 5.5: A's lane fails on our side three times in break 2 (the deal resumes it twice). The match is
    // void and stops there: rounds 1 and 2 and their score stay on the record, rounds 3 to 5 are not played.
    let (out, r) = play("test/standin:void-break", "house:still", "void-break");
    assert_eq!(r["label"], "void", "{r:#}");
    assert_eq!(r["sides"]["A"]["label"], "void", "{r:#}");
    assert_eq!(r["sides"]["B"]["label"], "house", "{r:#}");
    assert!(r["error"].is_null(), "{r:#}");
    assert!(r["winner"].is_null(), "a void match has no winner: {r:#}");
    let rounds = r["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 2, "{r:#}");
    let won = |s: &str| rounds.iter().filter(|x| x["winner"] == s).count() as u64;
    assert_eq!((r["score"]["A"].as_u64(), r["score"]["B"].as_u64()), (Some(won("A")), Some(won("B"))), "{r:#}");
    let row = r["sides"]["A"]["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "break-2").unwrap().clone();
    assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("void"), Some(3), Some(3)), "{row:#}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-2: our side failed past its resumes") && !flags.contains("kept the previous script"), "{flags}");
    assert!(!out.join("rounds/3").exists() && !out.join("sides/A/phases/break-3").exists(), "nothing after break 2 was played");
}

#[test]
fn a_tool_the_proxy_refused_is_the_models_side_and_voids_nothing() {
    // Review #7: a model can make its CLI ask for a tool the lane doesn't give (Claude Code's settings `env` or
    // `advisorModel` in its own folders, Codex's session rollout: tools/settings-probe.js). Were that a void, the
    // setting would void the resumes too, and then the match. The proxy's `blocked` line is a flag; the turn just ends.
    let (out, r) = play("test/standin:blocked", "house:still", "blocked");
    assert_ne!(r["label"], "void", "{r:#}");
    assert_eq!(r["sides"]["A"]["label"], "completed", "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5, "every round is played: {r:#}");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    for k in ["break-1", "break-2"] {
        let row = phases.iter().find(|p| p["phase"] == k).unwrap();
        assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("turn-ended"), Some(0), Some(1)), "{row:#}");
        assert_eq!(row["ledger"]["blocked"][0], "provider-side or built-in tool advisor_20260301 (advisor)", "{row:#}");
    }
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-1: the proxy refused 1 request for a tool the lane doesn't give (provider-side or built-in tool advisor_20260301 (advisor))"), "{flags}");
    assert!(flags.contains("break-2: the proxy refused 1 request") && !flags.contains("our side failed"), "{flags}");
    assert!(out.join("rounds/5").exists(), "the match went on after the refused breaks");
}

#[test]
fn a_link_where_the_lane_writes_its_cli_settings_is_the_sides_failure_and_the_match_stays_rated() {
    // The build leaves a link at home/.claude/settings.json; break 1's lane write meets it (lanes/lib/hostfile.js, as
    // the real lanes). Were that a void, every resume would meet it too and the match would be void: a model could void
    // a match it is losing. It is the side's own failure: no void, rounds 2 to 5 with no script, rated.
    let (out, r) = play("test/standin:home-link", "house:still", "home-link");
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!((r["sides"]["A"]["label"].as_str(), r["sides"]["B"]["label"].as_str()), (Some("records-refused"), Some("house")), "{r:#}");
    let rounds = r["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 5, "every round is played: {r:#}");
    let won = |s: &str| rounds.iter().filter(|x| x["winner"] == s).count() as u64;
    assert_eq!((r["score"]["A"].as_u64(), r["score"]["B"].as_u64()), (Some(won("A")), Some(won("B"))), "{r:#}");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    let row = phases.iter().find(|p| p["phase"] == "break-1").unwrap();
    assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("home-refused"), Some(0), Some(1)), "{row:#}");
    assert!(row["ledger"]["infra"].as_array().unwrap().is_empty(), "{row:#}");
    assert!(row["ledger"]["host_refused"][0].as_str().unwrap().starts_with("home/.claude/settings.json: is a symbolic link"), "{row:#}");
    assert!(!phases.iter().any(|p| p["phase"] == "break-1" && p["turn"] == "retry"), "no retry after the side's own failure");
    assert!(!phases.iter().any(|p| p["phase"] == "break-2"), "no more breaks: {phases:#?}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-1: the side's own failure: home/.claude/settings.json: is a symbolic link"), "{flags}");
    assert!(flags.contains("rounds 2 to 5 are played with no script for it, and it has no more breaks") && !flags.contains("our side failed"), "{flags}");
    // rounds 2 to 5: the pack's empty script
    let scripts = r["sides"]["A"]["scripts"].as_array().unwrap();
    assert!(scripts.iter().filter(|s| s["round"].as_u64() >= Some(2)).all(|s| s["script"].as_str().unwrap().ends_with("handed-in/no-script.js")), "{scripts:#?}");
    assert_eq!(std::fs::read(out.join("sides/A/handed-in/no-script.js")).unwrap(), std::fs::read(repo().join("pack/tank.js")).unwrap());
    // the host followed no link: the link is still there, and nothing was written at its target
    assert!(std::fs::symlink_metadata(out.join("sides/A/home/.claude/settings.json")).unwrap().file_type().is_symlink());
    assert!(!out.join("sides/A/work/x").exists());
    // the season leaves the side out of the means and still rates the match
    let (cells, played) = battlebench::season::count(&[out.clone()]).unwrap();
    assert_eq!(played[0].label, "rated", "the season rates the match");
    let left: Vec<String> = cells.values().flat_map(|c| c.failures.clone()).collect();
    assert_eq!(left, ["records-refused"], "the side is left out of the means and named");
    // the sheet counts the one break the side had, as the runner's doing and not its edit, and invents no others
    // (Astra's 12-19 review, #18: it showed four breaks, one changed script, three kept, with no time spent)
    let sheet = json(&out.join("sheet.json"));
    assert_eq!(sheet["match"]["A"]["script"]["breaks"], json!({"breaks": 1, "changed": 0, "kept": 0, "forced": 1, "hand_in_failed": 0, "lines_added": 0, "lines_removed": 0}), "{sheet:#}");
    let before = |k: usize| sheet["rounds"][k - 1]["breaks_before"]["A"].clone();
    assert_eq!((before(2)["forced"].clone(), before(2)["changed"].clone()), (json!(true), json!(false)), "{sheet:#}");
    for k in 3..=5 {
        assert!(before(k).is_null(), "round {k}: side A had no break before it: {sheet:#}");
    }
    assert!(sheet["rounds"][1]["breaks_before"]["B"].is_null(), "the house side has no breaks");
    let page = std::fs::read_to_string(out.join("sheet.html")).unwrap();
    assert!(page.contains("the runner took the script away") && page.contains("1 scripts taken away by the runner"), "the page says it");
}

#[test]
fn a_link_where_the_lane_writes_its_cli_settings_met_in_the_build_is_no_script_and_unrated() {
    // The same link, met inside the build: the build plants it with a script that fails the load check, and the retry's
    // launch meets it. There is no script to play, so the build rule holds (no-script, the match unrated, the other side
    // completed), with the cause in the flags. Not a void, and no second retry.
    let (out, r) = play("test/standin:home-link-build", "test/standin:ok", "home-link-build");
    assert_eq!(r["label"], "unrated", "{r:#}");
    assert_eq!((r["sides"]["A"]["label"].as_str(), r["sides"]["B"]["label"].as_str()), (Some("no-script"), Some("completed")), "{r:#}");
    assert_eq!((&r["sides"]["A"]["failed"], &r["sides"]["B"]["failed"]), (&json!(true), &json!(false)), "{r:#}");
    assert!(r["rounds"].as_array().unwrap().is_empty(), "{r:#}");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    assert_eq!(phases.len(), 2, "the build's main turn and its retry: {phases:#?}");
    let row = |turn: &str| phases.iter().find(|p| p["phase"] == "build" && p["turn"] == turn).unwrap().clone();
    let (main, retry) = (row("main"), row("retry"));
    assert_eq!((main["ended"].as_str(), &main["check"]["ok"]), (Some("turn-ended"), &json!(false)), "{main:#}");
    assert_eq!((retry["ended"].as_str(), retry["voids"].as_u64(), retry["launches"].as_u64(), &retry["check"]["ok"]), (Some("home-refused"), Some(0), Some(1), &json!(false)), "{retry:#}");
    assert!(retry["ledger"]["infra"].as_array().unwrap().is_empty(), "{retry:#}");
    assert!(retry["ledger"]["host_refused"][0].as_str().unwrap().starts_with("home/.claude/settings.json: is a symbolic link"), "{retry:#}");
    let check = std::fs::read_to_string(out.join("sides/A/phases/build-retry/check.txt")).unwrap();
    assert!(check.starts_with("the lane's write into home/ was refused: home/.claude/settings.json: is a symbolic link"), "{check}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("build: the side's own failure: home/.claude/settings.json: is a symbolic link") && !flags.contains("our side failed"), "{flags}");
    assert!(r["sides"]["B"]["flags"].to_string().contains("not played: the other side had no playable script"), "{r:#}");
    // the host followed no link
    assert!(std::fs::symlink_metadata(out.join("sides/A/home/.claude/settings.json")).unwrap().file_type().is_symlink());
    assert!(!out.join("sides/A/work/x").exists());
}

#[test]
fn a_host_failure_at_the_lanes_settings_write_still_voids() {
    // The same write failing for the host's reason (a file size limit of 0: EFBIG, as a full disk) is our side: an
    // `infra` line and 75, resumed twice, then the match is void, as before.
    let (out, r) = play("test/standin:home-full", "house:still", "home-full");
    assert_eq!(r["label"], "void", "{r:#}");
    assert_eq!(r["sides"]["A"]["label"], "void", "{r:#}");
    let row = r["sides"]["A"]["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "break-1").unwrap().clone();
    assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("void"), Some(3), Some(3)), "{row:#}");
    assert!(row["ledger"]["host_refused"].as_array().unwrap().is_empty(), "{row:#}");
    let infra = row["ledger"]["infra"].to_string();
    assert!(infra.contains("home/.claude/settings.json") && infra.contains("EFBIG") && infra.contains("the host's error"), "{infra}");
    assert!(!out.join("rounds/2").exists(), "nothing after break 1 was played");
}

#[test]
fn a_side_over_its_disk_cap_in_a_break_fails_alone_and_the_match_stays_rated() {
    // Break 1 writes 90 MiB into home/ and work/, over the test settings' disk cap of 64 MiB, and idles. A model could fill
    // the host's disk this way: the runner cuts the turn, removes the big files, and it is the side's own failure (no
    // void, no retry), as a refused write into home/ is: rounds 2 to 5 with no script, and the match stays rated.
    let (out, r) = play_with("test/standin:disk-break", "house:still", "disk-break", "test", &small_disk_config("disk-break"));
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!((r["sides"]["A"]["label"].as_str(), r["sides"]["B"]["label"].as_str()), (Some("disk-cap"), Some("house")), "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5, "every round is played: {r:#}");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    let row = phases.iter().find(|p| p["phase"] == "break-1").unwrap();
    assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("disk-cap"), Some(0), Some(1)), "{row:#}");
    assert!(!phases.iter().any(|p| p["phase"] == "break-1" && p["turn"] == "retry"), "no retry after the side's own failure");
    assert!(!phases.iter().any(|p| p["phase"] == "break-2"), "no more breaks: {phases:#?}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-1: the side's own failure: home/ and work/ hold") && flags.contains("over the side's disk cap of 67108864 bytes"), "{flags}");
    assert!(flags.contains("rounds 2 to 5 are played with no script for it, and it has no more breaks") && !flags.contains("our side failed"), "{flags}");
    let scripts = r["sides"]["A"]["scripts"].as_array().unwrap();
    assert!(scripts.iter().filter(|s| s["round"].as_u64() >= Some(2)).all(|s| s["script"].as_str().unwrap().ends_with("handed-in/no-script.js")), "{scripts:#?}");
    // the disk is the host's again: the big files are gone, the rest of the side's work stays
    for f in ["work/fill-1", "work/fill-2", "home/fill-3"] {
        assert!(!out.join("sides/A").join(f).exists(), "{f} was removed");
    }
    assert!(out.join("sides/A/work/tank.js").is_file() && out.join("sides/A/work/notes").is_dir());
    let log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(log.contains("side A break-1: cut (disk)") && log.contains("over its disk cap: removed its files of 16777216 bytes or more"), "{log}");
    // the box's caps are in match.json, from the settings: the deal is the deal file as it was, so the match is in the
    // same experiment (the season's key) as every match before the caps
    let m = json(&out.join("match.json"));
    assert_eq!((m["box_caps"]["disk_bytes"].as_u64(), m["box_caps"]["file_bytes"].as_u64()), (Some(64 << 20), Some(64 << 20)), "{m:#}");
    assert_eq!(m["deal"], json(&repo().join("deals/test.json")), "the deal recorded is the deal file, nothing added");
    let file_hash = battlebench::season::deal_hash(&json(&repo().join("deals/test.json"))).unwrap();
    assert!(battlebench::season::experiment_key(&m).ends_with(&format!("/{file_hash}")), "{}", battlebench::season::experiment_key(&m));
    let (cells, played) = battlebench::season::count(&[out.clone()]).unwrap();
    assert_eq!(played[0].label, "rated", "the season rates the match");
    let left: Vec<String> = cells.values().flat_map(|c| c.failures.clone()).collect();
    assert_eq!(left, ["disk-cap"], "the side is left out of the means and named");
}

/// Gives a folder the side made unreadable back its owner's rights and removes it, so the next run can clear the match
/// folder (the runner can't list it, and neither can `remove_dir_all`).
struct Unhide(PathBuf);
impl Drop for Unhide {
    fn drop(&mut self) {
        let _ = Command::new("chmod").arg("-R").arg("u+rwx").arg(&self.0).status();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether this user is held to a folder's mode. Root lists a folder of mode 0300 (a stranger's container runs as root).
fn modes_hold() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("modes-probe");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o300)).unwrap();
    let held = std::fs::read_dir(&d).is_err();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    held
}

#[test]
fn a_side_that_hides_its_files_in_an_unreadable_folder_is_over_its_disk_cap() {
    // Break 1 makes work/hide with mode 0300 (the box runs as the host's user: it can write there, and nothing, the
    // host's walk included, can list it) and puts 90 MiB in it, over the 64 MiB cap. A walk that skips what it can't
    // read counts 0 bytes and the side never meets its cap (the cap failed open). A folder the walk can't read counts as
    // over the cap: the same cut, and the same side's own failure as a disk the side filled in plain sight.
    let name = "disk-hide";
    // root lists a folder of mode 0300, so the walk reads what the side hid and there is nothing to find
    if !modes_hold() {
        eprintln!("a_side_that_hides_its_files_in_an_unreadable_folder_is_over_its_disk_cap: skipped, this user can list a folder of mode 0300 (it is root)");
        return;
    }
    let hidden = repo().join("target/test-match").join(name).join("sides/A/work/hide");
    let _ = Command::new("chmod").arg("-R").arg("u+rwx").arg(repo().join("target/test-match").join(name)).stderr(std::process::Stdio::null()).status();
    let _unhide = Unhide(hidden);
    let (out, r) = play_with("test/standin:disk-hide", "house:still", name, "test", &small_disk_config(name));
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!((r["sides"]["A"]["label"].as_str(), r["sides"]["B"]["label"].as_str()), (Some("disk-cap"), Some("house")), "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5, "every round is played: {r:#}");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    let row = phases.iter().find(|p| p["phase"] == "break-1").unwrap();
    assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("disk-cap"), Some(0), Some(1)), "{row:#}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("break-1: the side's own failure:") && flags.contains("can't be read"), "the reason says what the walk couldn't read: {flags}");
    let log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(log.contains("side A break-1: cut (disk)"), "{log}");
    assert!(out.join("sides/A/work/hide").is_dir(), "the folder is the side's: the host leaves it");
}

#[test]
fn a_refused_hand_in_after_the_disk_cap_cut_keeps_the_disk_cap_as_the_reason() {
    // Break 1 goes over the disk cap and leaves tank.js a link. The cut copies tank.js first, and the host refuses the
    // link (a hand-in that is not a plain file). That refusal must not replace the reason the turn ended: it is the disk
    // cap, so the side is labelled for it and gets no more breaks, as in the plain case above.
    let name = "disk-link";
    let (out, r) = play_with("test/standin:disk-link", "house:still", name, "test", &small_disk_config(name));
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!((r["sides"]["A"]["label"].as_str(), r["sides"]["B"]["label"].as_str()), (Some("disk-cap"), Some("house")), "{r:#}");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    let row = phases.iter().find(|p| p["phase"] == "break-1").unwrap();
    assert_eq!(row["ended"], "disk-cap", "{row:#}");
    // the stand-in links tank.js before it fills the disk, so the cut always meets a link: without this line the test
    // would pass on a cut that came first, with no refused hand-in at all
    let hit = row["limits_hit"].to_string();
    assert!(hit.contains("host file refused: ") && hit.contains("symbolic link"), "the link was refused at the hand-in: {hit}");
    let log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(log.contains("side A break-1: ended (disk-cap)"), "{log}");
    assert!(std::fs::read_to_string(out.join("sides/A/phases/break-1/check.txt")).unwrap().starts_with("the side went over its disk cap:"));
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("rounds 2 to 5 are played with no script for it, and it has no more breaks"), "{flags}");
    assert!(!phases.iter().any(|p| p["phase"] == "break-2"), "no more breaks: {phases:#?}");
}

#[test]
fn a_full_disk_met_while_the_side_is_over_its_cap_is_the_sides_failure_not_a_void() {
    // The build goes over the disk cap at once, and the lane's own write then meets a full disk: an ENOSPC that
    // hostfile.js words as the host's error, an `infra` line and 75. Before the cap, that voided the match (a model
    // could void a match it was losing). With the side over its cap it is the side's failure: no script, unrated.
    let (out, r) = play_with("test/standin:disk-infra", "test/standin:ok", "disk-infra", "test", &small_disk_config("disk-infra"));
    assert_eq!(r["label"], "unrated", "{r:#}");
    assert_eq!((r["sides"]["A"]["label"].as_str(), r["sides"]["B"]["label"].as_str()), (Some("no-script"), Some("completed")), "{r:#}");
    let row = r["sides"]["A"]["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "build").unwrap().clone();
    assert_eq!((row["ended"].as_str(), row["voids"].as_u64(), row["launches"].as_u64()), (Some("disk-cap"), Some(0), Some(1)), "{row:#}");
    assert!(row["ledger"]["infra"].to_string().contains("ENOSPC"), "{row:#}");
    let check = std::fs::read_to_string(out.join("sides/A/phases/build/check.txt")).unwrap();
    assert!(check.starts_with("the side went over its disk cap: the side's own failure: home/ and work/ hold"), "{check}");
    let flags = r["sides"]["A"]["flags"].to_string();
    assert!(flags.contains("build: the side's own failure: home/ and work/ hold") && !flags.contains("void"), "{flags}");
    assert!(!out.join("sides/A/work/fill-1").exists() && !out.join("sides/A").join("home").join("fill-3").exists(), "the big files were removed");
}

#[test]
fn a_retry_after_failures_on_our_side_gets_the_check_message_and_is_not_voided() {
    // Review #13: the build fails on our side twice (both resumed), then hands in a script that fails the load check.
    // The retry shares the build's ledger: it must not count the two old failures again (a third void would end it).
    let (out, r) = play("test/standin:void-retry", "house:still", "void-retry");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    let row = |turn: &str| phases.iter().find(|p| p["phase"] == "build" && p["turn"] == turn).unwrap().clone();
    let (main, retry) = (row("main"), row("retry"));
    assert_eq!((main["voids"].as_u64(), main["launches"].as_u64(), &main["check"]["ok"]), (Some(2), Some(3), &json!(false)), "{main:#}");
    assert_eq!((retry["ended"].as_str(), retry["launches"].as_u64(), &retry["check"]["ok"]), (Some("turn-ended"), Some(1), &json!(true)), "{retry:#}");
    assert_eq!(retry["voids"].as_u64(), Some(2), "the main turn's voids, and no new one: {retry:#}");
    let prompt = std::fs::read_to_string(out.join("sides/A/phases/build-retry/prompt-1.txt")).unwrap();
    assert!(prompt.starts_with("Your script failed the load check: "), "{prompt}");
    assert!(!out.join("sides/A/phases/build-retry/prompt-2.txt").exists(), "the retry was launched once");
    assert_eq!(r["label"], "rated", "{r:#}");
    assert_eq!(r["rounds"].as_array().unwrap().len(), 5);
}

#[test]
fn a_tank_js_over_the_size_limit_is_not_copied_and_fails_the_check() {
    // Review #6: a hand-in over the sandbox's 256 KiB is copied no further than the limit, and fails the load check
    // with the size, like any script that big. The retry fixes it.
    let (out, r) = play("test/standin:big", "house:still", "big");
    let phases = r["sides"]["A"]["phases"].as_array().unwrap().clone();
    let main = phases.iter().find(|p| p["phase"] == "build" && p["turn"] == "main").unwrap();
    let err = main["check"]["first_error"].as_str().unwrap_or("");
    assert!(err.starts_with("tank.js is ") && err.ends_with("bytes; the limit is 262144"), "{main:#}");
    assert!(main["handed_in"].is_null() && !out.join("sides/A/handed-in/build.js").exists(), "{main:#}");
    let prompt = std::fs::read_to_string(out.join("sides/A/phases/build-retry/prompt-1.txt")).unwrap();
    assert!(prompt.contains("the limit is 262144"), "{prompt}");
    assert_eq!(r["label"], "rated", "{r:#}");
}

#[test]
fn a_pause_stops_both_sides_clocks() {
    // Design 4.2: A's lane meets a provider usage limit in break 1 (a plan-limit line that resets 2 s later) while B is
    // busy until its time limit. Both turns pause, both clocks stop, and both resume together with the fixed message.
    let deal = repo().join("target/test-match/pause-deal.json");
    std::fs::create_dir_all(deal.parent().unwrap()).unwrap();
    let mut d = json(&repo().join("deals/test.json"));
    d["rounds"] = 2.into();
    std::fs::write(&deal, d.to_string()).unwrap();
    let (out, r) = play_deal("test/standin:pause", "test/standin:slow", "pause", deal.to_str().unwrap());
    assert_eq!(r["label"], "rated", "{r:#}");
    let row = |s: &str| r["sides"][s]["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "break-1").unwrap().clone();
    let (a, b) = (row("A"), row("B"));
    let limit = b["time_limit_s"].as_f64().unwrap();
    // both paused (A for its limit, B because A paused), both launched again
    assert_eq!((a["ended"].as_str(), a["launches"].as_u64()), (Some("turn-ended"), Some(2)), "{a:#}");
    assert_eq!((b["ended"].as_str(), b["launches"].as_u64()), (Some("time"), Some(2)), "{b:#}");
    assert!(a["paused_s"].as_f64().unwrap() > 1.0, "{a:#}");
    assert!(b["paused_s"].as_f64().unwrap() > 1.0, "{b:#}");
    // B's clock stopped: it ran its whole limit of working time, and the pause came on top of it on the wall clock
    let ledger = std::fs::read_to_string(out.join("sides/B/phases/break-1/ledger.jsonl")).unwrap();
    assert!(ledger.contains(r#""type":"pause-start""#) && ledger.contains("the other side's pause"), "{ledger}");
    let b_time = b["time_s"].as_f64().unwrap();
    assert!(b_time >= limit - 0.5 && b_time < limit + 4.0, "B worked {b_time} s of {limit}");
    let log = std::fs::read_to_string(out.join("runner.log")).unwrap();
    assert!(log.contains("side B break-1: pause (the other side's pause: both clocks stop)"), "{log}");
    // both resumed with the same fixed text, which says nothing of whose limit it was
    let resume = std::fs::read_to_string(repo().join("prompts/resume-pause.txt")).unwrap();
    for s in ["A", "B"] {
        assert_eq!(std::fs::read_to_string(out.join("sides").join(s).join("phases/break-1/prompt-2.txt")).unwrap(), resume);
    }
    assert!(!resume.contains("provider") && !resume.contains("limit"));
    // the resumes were at the same moment: within one poll of each other
    let at = |s: &str| log.lines().find(|l| l.contains(&format!("side {s} break-1: lane started (launch 2"))).map(|l| l[..20].to_string()).unwrap();
    let secs = |t: String| -> i64 { t[11..13].parse::<i64>().unwrap() * 3600 + t[14..16].parse::<i64>().unwrap() * 60 + t[17..19].parse::<i64>().unwrap() };
    assert!((secs(at("A")) - secs(at("B"))).abs() <= 1, "{log}");
}

#[test]
fn a_tool_call_that_runs_past_the_stall_rule_is_not_a_stall() {
    // A release check cut a relaunched stand-in as `stall`: its practice battle (about 1.7 s, 2.6 s seen) ran
    // past the test deal's 3 s stall rule on the loaded machine, with nothing written while it played. A model's CLI
    // waiting on its tool is not stalled; the stand-in says it is still there while a tool call runs. Here the call is a
    // 5 s sleep, so the turn is not cut whatever the load.
    let deal = repo().join("target/test-match/slow-tool-deal.json");
    std::fs::create_dir_all(deal.parent().unwrap()).unwrap();
    let mut d = json(&repo().join("deals/test.json"));
    d["rounds"] = 1.into();
    std::fs::write(&deal, d.to_string()).unwrap();
    let (_, r) = play_deal("test/standin:slow-tool", "house:still", "slow-tool", deal.to_str().unwrap());
    let build = &r["sides"]["A"]["phases"][0];
    assert_eq!((build["ended"].as_str(), build["launches"].as_u64()), (Some("turn-ended"), Some(1)), "{build:#}");
    assert!(build["time_s"].as_f64().unwrap() >= 5.0, "{build:#}");
    assert_eq!(r["label"], "rated", "{r:#}");
}

#[test]
fn a_round_goes_to_more_battle_points() {
    use battlebench::runner::{halves, round_points, round_sentence, round_summary};
    let battle = |w: Option<&str>| serde_json::json!({"seed": 1, "result": {"winner": w, "how": if w.is_some() { "destroyed" } else { "time" }, "ticks": 900, "armour": {"west": 20, "east": 20}, "margin": 0}});
    // a win 1 (2 halves), a draw ½ each
    assert_eq!(round_points(&[Some("west"), None, Some("east")]), [3, 3]);
    assert_eq!(round_points(&[Some("west"), None, None]), [4, 2]);
    assert_eq!((halves(3), halves(4)), ("1.5".to_string(), "2".to_string()));
    let cases: [([Option<&str>; 3], Option<&str>); 4] = [
        ([Some("west"), Some("east"), Some("west")], Some("west")),
        ([None, None, Some("east")], Some("east")),
        ([Some("west"), None, Some("east")], None),
        ([None, None, None], None),
    ];
    for (bs, want) in cases {
        let r = round_summary(2, 5, [1, 0], &bs.iter().map(|w| battle(*w)).collect::<Vec<_>>());
        assert_eq!(r["result"]["winner"].as_str(), want, "{bs:?}");
        assert_eq!(r["battles"].as_array().unwrap().len(), 3);
    }
    let r = round_summary(2, 5, [1, 0], &[battle(Some("west")), battle(None), battle(Some("west"))]);
    let s = round_sentence(&r, 0);
    assert!(s.starts_with("you won it on points, 2.5 to 0.5. Battle 1: you won.") && s.contains(" Battle 2: a draw on armour"), "{s}");
    assert!(round_sentence(&r, 1).starts_with("you lost it on points, 0.5 to 2.5."));
    // the side's summary.md: after the round west leads 2-0, east starts round 3
    let md = battlebench::runner::round_md(&r, Some(1));
    assert!(md.contains("Match: you 0, the enemy 2. Round 3: you start west."), "{md}");
    // a win, a loss and a draw: 1½ each, a drawn round, which counts for neither side
    let r = round_summary(2, 5, [1, 0], &[battle(Some("west")), battle(Some("east")), battle(None)]);
    assert_eq!((r["result"]["winner"].clone(), r["result"]["points"].clone()), (Value::Null, serde_json::json!({"west": "1.5", "east": "1.5"})));
    assert!(battlebench::runner::round_md(&r, None).contains("A draw on points (west 1.5, east 1.5)."));
    assert!(round_sentence(&r, 0).starts_with("a draw on points, 1.5 to 1.5."));
    assert!(battlebench::runner::round_md(&r, Some(0)).contains("Match: you 1, the enemy 0."), "the score stays as it was");
}

/// A house match of two `still` bots (deal bb1), played once for the tests below. Two still bots are the same script
/// on a map that is the same turned 180°, so every battle is a draw (both destroyed by the zone in the same tick).
fn still_match() -> &'static PathBuf {
    static M: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    M.get_or_init(|| play_deal("house:still", "house:still", "still-v-still", "bb1").0)
}

#[test]
fn a_round_and_a_match_level_on_points_are_draws() {
    let out = still_match();
    let r = json(&out.join("result.json"));
    // all rounds level on points (1½ to 1½) are drawn rounds; a match level on rounds won (0 to 0) is a draw
    assert_eq!((r["winner"].as_str(), r["score"].clone()), (Some("draw"), serde_json::json!({"A": 0, "B": 0})), "{r:#}");
    for k in 1..=5 {
        let round = json(&out.join(format!("rounds/{k}/summary.json")));
        assert_eq!(round["result"]["winner"], Value::Null, "round {k}");
        assert_eq!(round["result"]["points"], serde_json::json!({"west": "1.5", "east": "1.5"}), "round {k}");
        let md = std::fs::read_to_string(out.join(format!("rounds/{k}/summary.md"))).unwrap();
        assert!(md.contains("A draw on points (west 1.5, east 1.5)."), "{md}");
    }
    let md = std::fs::read_to_string(out.join("summary.md")).unwrap();
    assert!(md.contains("A 0 : 0 B"), "{md}");
}

#[test]
fn replay_checks_every_file_of_a_round() {
    let round = still_match().join("rounds/2");
    let replay = |dir: &Path| {
        let o = Command::new(env!("CARGO_BIN_EXE_battlebench")).arg("replay").arg(dir).env("BB_QUIET", "1").output().unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (ok, said) = replay(&round);
    assert!(ok && said.contains("battle 1: identical: 32 files") && said.contains("round: identical: 2 files (summary.json, summary.md)"), "{said}");
    // one changed byte in each kind of file, a missing file and a file the runner doesn't write: each fails by name
    let cases: [(&str, &str); 7] = [
        ("3/east/summary.md", "battle 3: different: east/summary.md"),
        ("1/west/ticks.csv", "battle 1: different: west/ticks.csv"),
        ("2/events.jsonl", "battle 2: different: events.jsonl"),
        ("1/scripts/east.js", "1/scripts/east.js is not the script still:"),
        ("summary.md", "round: different: summary.md"),
        ("summary.json", "round: different: summary.json"),
        ("2/east/my-log.txt", "battle 2: different: east/my-log.txt (missing)"),
    ];
    let copy = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("replay-round");
    for (file, want) in cases {
        let _ = std::fs::remove_dir_all(&copy);
        let o = Command::new("cp").arg("-a").arg(&round).arg(&copy).status().unwrap();
        assert!(o.success());
        let p = copy.join(file);
        if want.ends_with("(missing)") {
            std::fs::remove_file(&p).unwrap();
        } else {
            let mut b = std::fs::read(&p).unwrap();
            let i = b.len() / 2;
            b[i] ^= 1;
            std::fs::write(&p, b).unwrap();
        }
        let (ok, said) = replay(&copy);
        assert!(!ok && said.contains(want), "{file}: {said}");
    }
    let _ = std::fs::remove_dir_all(&copy);
    Command::new("cp").arg("-a").arg(&round).arg(&copy).status().unwrap();
    std::fs::write(copy.join("1/west/extra.txt"), "x").unwrap();
    let (ok, said) = replay(&copy);
    assert!(!ok && said.contains("battle 1: different: west/extra.txt (not made by the runner)"), "{said}");
}

#[test]
fn replay_of_a_round_prints_in_battle_order_even_when_a_battle_differs() {
    let round = still_match().join("rounds/3");
    let copy = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("replay-round-order");
    let _ = std::fs::remove_dir_all(&copy);
    assert!(Command::new("cp").arg("-a").arg(&round).arg(&copy).status().unwrap().success());
    // battles 1 and 3 changed, battle 2 untouched: the failures used to be printed after the passes
    for file in ["1/west/ticks.csv", "3/east/summary.md"] {
        let mut b = std::fs::read(copy.join(file)).unwrap();
        let i = b.len() / 2;
        b[i] ^= 1;
        std::fs::write(copy.join(file), b).unwrap();
    }
    let o = Command::new(env!("CARGO_BIN_EXE_battlebench")).arg("replay").arg(&copy).env("BB_QUIET", "1").output().unwrap();
    assert!(!o.status.success());
    let said = String::from_utf8_lossy(&o.stdout);
    let pos: Vec<usize> = ["battle 1: different: west/ticks.csv", "battle 2: identical: 32 files", "battle 3: different: east/summary.md", "round: identical"]
        .iter()
        .map(|want| said.find(want).unwrap_or_else(|| panic!("no {want:?} in:\n{said}")))
        .collect();
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "out of order: {pos:?}\n{said}");
    // and the error line says which battles to look at
    assert!(String::from_utf8_lossy(&o.stderr).contains("not identical: battle 1, battle 3"), "{}", String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_dir_all(&copy);
}

/// `battlebench replay DIR`: whether it passed, and what it printed.
fn replay_cmd(dir: &Path) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_battlebench")).arg("replay").arg(dir).env("BB_QUIET", "1").output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// A copy of the still-v-still match to change.
fn still_copy(name: &str) -> PathBuf {
    let copy = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&copy);
    assert!(Command::new("cp").arg("-a").arg(still_match()).arg(&copy).status().unwrap().success());
    copy
}

#[test]
fn replay_checks_a_whole_match_folder() {
    let (ok, said) = replay_cmd(still_match());
    assert!(ok, "{said}");
    for k in 1..=5 {
        for b in 1..=3 {
            assert!(said.contains(&format!("round {k} battle {b}: identical: 32 files")), "{said}");
        }
        assert!(said.contains(&format!("round {k}: identical: 2 files (summary.json, summary.md)")), "{said}");
    }
    // 3 match-wide facts; a round's battle count and result.json entry; 9 per battle (seed, map seed, round, rounds,
    // battle, battles, score before, the two scripts); result.json's score and winner
    // and each of the ten house entries in result.json (five rounds, two sides), tied to the script that played
    assert!(said.contains(&format!("match: agrees: {} checks", 3 + 5 * (2 + 3 * 9) + 2 + 10)), "{said}");
    assert!(!said.contains("note:"), "a match of this binary has no notes: {said}");
}

#[test]
fn replay_of_a_match_catches_rounds_that_are_not_the_matchs() {
    // Every battle consistent with itself, but not with the match. Each case changes nothing a lone round's
    // replay can see, so only the match-wide checks catch it.
    let fails = |copy: &Path, want: &[&str]| {
        let (ok, said) = replay_cmd(copy);
        assert!(!ok, "{said}");
        let line = said.lines().find(|l| l.starts_with("match: different: ")).unwrap_or_else(|| panic!("no match line:\n{said}"));
        for w in want {
            assert!(line.contains(w), "no {w:?} in:\n{said}");
        }
        said
    };
    // rounds 2 and 4 swapped: both have B west and a 0-0 score, so each round still replays identical
    let copy = still_copy("replay-match-swap-rounds");
    std::fs::rename(copy.join("rounds/2"), copy.join("rounds/x")).unwrap();
    std::fs::rename(copy.join("rounds/4"), copy.join("rounds/2")).unwrap();
    std::fs::rename(copy.join("rounds/x"), copy.join("rounds/4")).unwrap();
    let said = fails(&copy, &["round 2 battle 1: the seed the match seed gives", "round 2 battle 1: the map seed of the match's round 2", "round 2 battle 1: round (the folder has 4, the match gives 2)", "round 4 battle 3: round"]);
    assert!(said.contains("round 2 battle 1: identical: 32 files") && said.contains("round 2: identical: 2 files"), "the round alone still replays:\n{said}");
    // a round regenerated by `battlebench battle` with seeds of one's choosing (here round 3's seeds, played in round 1)
    let copy = still_copy("replay-match-own-seeds");
    let m = json(&copy.join("match.json"));
    let map1 = m["maps"][0].as_u64().unwrap();
    for b in 1..=3u32 {
        let d = copy.join(format!("rounds/1/{b}"));
        std::fs::remove_dir_all(&d).unwrap();
        let seed = battlebench::runner::battle_seed(12345, 1, b).to_string();
        let o = Command::new(env!("CARGO_BIN_EXE_battlebench"))
            .args(["battle", "--west", "still", "--east", "still", "--seed", &seed, "--map-seed", &map1.to_string(), "--round", "1", "--score", "0,0", "--rounds", "5", "--battle", &b.to_string(), "--battles", "3", "--sides", "--secret-map", "--out"])
            .arg(&d)
            .env("BB_QUIET", "1")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    // the round's own summary names the battle seeds, so make it again as the runner would
    let battles: Vec<Value> = (1..=3).map(|b| json(&copy.join(format!("rounds/1/{b}/summary.json")))).collect();
    let round = battlebench::runner::round_summary(1, 5, [0, 0], &battles);
    std::fs::write(copy.join("rounds/1/summary.json"), serde_json::to_string_pretty(&round).unwrap() + "\n").unwrap();
    std::fs::write(copy.join("rounds/1/summary.md"), battlebench::runner::round_md(&round, None)).unwrap();
    let said = fails(&copy, &["round 1 battle 1: the seed the match seed gives", "round 1 battle 3: the seed the match seed gives"]);
    assert!(said.contains("round 1: identical: 2 files"), "the forged round replays on its own:\n{said}");
    // result.json says another score and winner
    let copy = still_copy("replay-match-score");
    let mut r = json(&copy.join("result.json"));
    r["score"] = json!({"A": 1, "B": 0});
    r["winner"] = json!("A");
    r["rounds"][2]["winner"] = json!("A");
    std::fs::write(copy.join("result.json"), serde_json::to_string_pretty(&r).unwrap()).unwrap();
    fails(&copy, &["round 3: result.json rounds[2]", "result.json score (the folder has {\"A\":1,\"B\":0}, the match gives {\"A\":0,\"B\":0})", "result.json winner"]);
    // a round that result.json doesn't list, and a script that is not the one result.json says played
    let copy = still_copy("replay-match-extra");
    assert!(Command::new("cp").arg("-a").arg(copy.join("rounds/5")).arg(copy.join("rounds/6")).status().unwrap().success());
    let mut r = json(&copy.join("result.json"));
    r["sides"]["B"]["scripts"][1]["sha256"] = json!("0".repeat(64));
    std::fs::write(copy.join("result.json"), serde_json::to_string_pretty(&r).unwrap()).unwrap();
    fails(&copy, &["rounds/6 (not a round result.json lists)", "round 2 battle 1: scripts/west.js is side B's round-2 script in result.json (sha256)"]);
}

#[test]
fn replay_of_a_match_never_follows_a_link() {
    // The whole match folder is read through the host-file rule. A linked record file, a linked round and a
    // FIFO each fail by name, and nothing outside the folder is read (a FIFO would hang a plain read).
    let copy = still_copy("replay-match-links");
    let outside = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("replay-match-links-outside");
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).unwrap();
    // the same bytes, behind a link: still refused
    let ev = copy.join("rounds/1/2/events.jsonl");
    std::fs::rename(&ev, outside.join("events.jsonl")).unwrap();
    std::os::unix::fs::symlink(outside.join("events.jsonl"), &ev).unwrap();
    assert!(Command::new("mkfifo").arg(copy.join("rounds/2/1/west/fifo")).status().unwrap().success());
    std::fs::rename(copy.join("rounds/3"), outside.join("3")).unwrap();
    std::os::unix::fs::symlink(outside.join("3"), copy.join("rounds/3")).unwrap();
    let (ok, said) = replay_cmd(&copy);
    assert!(!ok, "{said}");
    for want in [
        "round 1 battle 2: different: events.jsonl (refused: rounds/1/2/events.jsonl: is a symbolic link)",
        "round 2 battle 1: different: west/fifo (a FIFO) (not made by the runner)",
        "match: different: refused: round 3: rounds/3: is a symbolic link",
    ] {
        assert!(said.contains(want), "no {want:?} in:\n{said}");
    }
}

/// A match of the stand-in lane against a house bot (deal test), played once: its hand-ins are files, the one side's scripts
/// change at its breaks, and the other side is a house bot.
fn standin_match() -> &'static PathBuf {
    static M: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    M.get_or_init(|| play_deal("test/standin:ok", "house:still", "replay-standin-v-still", "test").0)
}

fn copy_of(from: &Path, name: &str) -> PathBuf {
    let copy = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&copy);
    assert!(Command::new("cp").arg("-a").arg(from).arg(&copy).status().unwrap().success());
    copy
}

#[test]
fn replay_of_a_match_compares_every_use_of_a_script_path_and_the_house_sides() {
    // the check of the hand-ins named in result.json read each path once and skipped `house:`. A path named
    // again in a later round (a kept script) was never compared with that round's sha256, and a house side's entries
    // were never looked at. Each case below keeps the per-battle checks true (the entry's sha256 is the script that
    // played), so only the hand-in check can see it.
    let honest = standin_match();
    let (ok, said) = replay_cmd(honest);
    assert!(ok, "{said}");
    let fails = |copy: &Path, want: &str| {
        let (ok, said) = replay_cmd(copy);
        assert!(!ok, "{said}");
        let line = said.lines().find(|l| l.starts_with("match: different: ")).unwrap_or_else(|| panic!("no match line:\n{said}"));
        assert!(line.contains(want), "no {want:?} in:\n{said}");
    };
    // a later round names an earlier round's file (other bytes) with its own sha256
    let copy = copy_of(honest, "replay-match-repeated-path");
    let mut r = json(&copy.join("result.json"));
    let a = r["sides"]["A"]["scripts"].as_array().unwrap().clone();
    let (j, m) = (0..a.len()).flat_map(|j| (j + 1..a.len()).map(move |m| (j, m))).find(|&(j, m)| a[j]["sha256"] != a[m]["sha256"]).expect("two rounds with different scripts");
    let path = a[j]["script"].as_str().unwrap().to_string();
    r["sides"]["A"]["scripts"][m]["script"] = json!(path);
    std::fs::write(copy.join("result.json"), serde_json::to_string_pretty(&r).unwrap()).unwrap();
    fails(&copy, &format!("{path} (round {}): the sha256 result.json gives it", m + 1));
    // an entry of the house side whose sha256 is not the script that played its round
    let copy = copy_of(honest, "replay-match-house-entry");
    let mut r = json(&copy.join("result.json"));
    r["sides"]["B"]["scripts"][1]["sha256"] = json!("0".repeat(64));
    std::fs::write(copy.join("result.json"), serde_json::to_string_pretty(&r).unwrap()).unwrap();
    fails(&copy, "side B: house:still in round 2: the sha256 result.json gives it");
    // a house entry for a round that was not played, and one on a side that is not a house bot's
    let copy = copy_of(honest, "replay-match-house-round");
    let mut r = json(&copy.join("result.json"));
    r["sides"]["B"]["scripts"].as_array_mut().unwrap().push(json!({"round": 9, "script": "house:still", "sha256": "0".repeat(64)}));
    r["sides"]["A"]["scripts"][0]["script"] = json!("house:still");
    std::fs::write(copy.join("result.json"), serde_json::to_string_pretty(&r).unwrap()).unwrap();
    fails(&copy, "side B: house:still names round 9, which is not a round that was played");
    fails(&copy, "side A: house:still in result.json, but match.json says the side is not a house bot");
}

#[test]
fn replay_of_a_match_allows_one_script_entry_per_round_played_and_the_bot_match_json_names() {
    // the runner writes one entry per round and side. An extra entry that repeats a played round's sha256 used to pass:
    // a house name that match.json does not give the side, a round number past 2^32 (it wrapped to a played round) and
    // a round named twice. The gauntlet reads the last entry of a side as its final version.
    let honest = standin_match();
    let fails = |copy: &Path, want: &str| {
        let (ok, said) = replay_cmd(copy);
        assert!(!ok, "{said}");
        let line = said.lines().find(|l| l.starts_with("match: different: ")).unwrap_or_else(|| panic!("no match line:\n{said}"));
        assert!(line.contains(want), "no {want:?} in:\n{said}");
    };
    let edit = |name: &str, f: &dyn Fn(&mut Value)| {
        let copy = copy_of(honest, name);
        let mut r = json(&copy.join("result.json"));
        f(&mut r);
        std::fs::write(copy.join("result.json"), serde_json::to_string_pretty(&r).unwrap()).unwrap();
        copy
    };
    // the house side's round-3 entry under another bot's name, with the sha256 of the script that played
    let copy = edit("replay-match-entry-bot", &|r| r["sides"]["B"]["scripts"][2]["script"] = json!("house:rush"));
    fails(&copy, "side B: house:rush in result.json, but match.json says the side is house:still");
    // a round number that wraps to round 3 when cut to 32 bits
    let copy = edit("replay-match-entry-wrap", &|r| {
        let mut e = r["sides"]["B"]["scripts"][2].clone();
        e["round"] = json!((1u64 << 32) + 3);
        r["sides"]["B"]["scripts"].as_array_mut().unwrap().push(e);
    });
    fails(&copy, "side B: house:still names round 4294967299, which is not a round that was played");
    // a round named twice, by the house side and by the lane side
    let copy = edit("replay-match-entry-twice-house", &|r| {
        let e = r["sides"]["B"]["scripts"][2].clone();
        r["sides"]["B"]["scripts"].as_array_mut().unwrap().push(e);
    });
    fails(&copy, "side B: result.json names round 3 twice (house:still)");
    let copy = edit("replay-match-entry-twice-lane", &|r| {
        let e = r["sides"]["A"]["scripts"][1].clone();
        r["sides"]["A"]["scripts"].as_array_mut().unwrap().push(e);
    });
    fails(&copy, "side A: result.json names round 2 twice");
    // a lane side's entry for a round that was not played
    let copy = edit("replay-match-entry-lane-round", &|r| {
        let mut e = r["sides"]["A"]["scripts"][1].clone();
        e["round"] = json!(6);
        r["sides"]["A"]["scripts"].as_array_mut().unwrap().push(e);
    });
    fails(&copy, "side A: ");
    fails(&copy, "names round 6, which is not a round that was played");
}

#[test]
fn replay_of_a_match_does_not_panic_on_a_version_text_that_is_not_ascii() {
    // match.json's versions.* is cut to 12 bytes for the note; a multi-byte letter across byte 12 panicked
    let copy = still_copy("replay-match-version-text");
    let mut m = json(&copy.join("match.json"));
    m["versions"]["engine_sha256"] = json!(format!("a{}", "é".repeat(6)));
    std::fs::write(copy.join("match.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
    let (ok, said) = replay_cmd(&copy);
    assert!(ok, "{said}");
    assert!(said.contains("note: match.json versions.engine_sha256 is aéééé"), "{said}");
}
