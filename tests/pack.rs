//! The pack: RULES.md, API.md and TOOLS.md carry the numbers of Rules::BB1 and
//! Limits::BB1 (a test fails when one differs), the example script as shipped plays full battles against `still` and
//! `wander`, no house bot code is in the pack, and summary.json carries the sandbox limits and the guest's hash.
use std::path::PathBuf;

use battlebench::api::{Controller, Outcome};
use battlebench::engine::Battle;
use battlebench::fmt::clock;
use battlebench::map::generate;
use battlebench::pack::{numbers_table, thousands};
use battlebench::record::{summary_json, Pov};
use battlebench::rules::Rules;
use battlebench::runner::{deal_words, fill, Deal};
use battlebench::sandbox::{controller, guest_sha256, Limits, Script, JS_HEAP};

fn pack(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("pack").join(name)).unwrap()
}

/// `1/20 s` steps as text: 850 -> "0:42.5".
fn at(t: u32) -> String {
    clock(t).trim_end_matches(".0").to_string()
}

#[test]
fn rules_md_has_the_numbers_of_bb1() {
    let r = Rules::BB1;
    let l = Limits::BB1;
    let rules = pack("RULES.md");
    let table = numbers_table(&r, &l);
    assert!(rules.contains(&table), "RULES.md's numbers table differs from Rules::BB1; `battlebench numbers` prints it:\n{table}");
    let sec = |t: u32| if t % 20 == 0 { (t / 20).to_string() } else { format!("{}", t as f64 / 20.0) };
    let tiles = |m: i64| battlebench::fmt::milli(m).trim_end_matches('0').to_string();
    for phrase in [
        format!("**{} ticks**", thousands(r.max_ticks as u64)),
        format!("at most {} seconds", sec(r.max_ticks)),
        format!("Ticks are numbered 0 to {}", thousands(r.max_ticks as u64 - 1)),
        format!("radius of **{} tiles**, and **{} armour**", tiles(r.tank_radius), r.armour),
        format!("needs **{} ticks** to reload", r.reload),
        format!("`drive × {}` tiles per tick ahead, or `drive × {}`", battlebench::fmt::milli(r.speed_ahead).trim_end_matches('0').to_string() + "0", battlebench::fmt::milli(r.speed_reverse).trim_end_matches('0')),
        format!("at most **{}° per tick**", r.hull_turn / 10),
        format!("at most **{}° per tick**", r.turret_turn / 10),
        format!("at most **{}** per tick when speeding up", tiles(r.accel)),
        format!("at most **{}** per tick\n   when slowing down", tiles(r.decel)),
        format!("**muzzle, {} tiles**", tiles(r.muzzle)),
        format!("Firing sets `reload` to {}", r.reload),
        format!("the view after a shot says\n{}", r.reload - 1),
        format!("exactly {} ticks after the last shot", r.reload),
        format!("move **{} tiles**, in four steps of {}", tiles(r.shell_speed), tiles(r.shell_speed / r.shell_substeps)),
        format!("**{} armour per hit**", r.damage),
        format!("at **{} tiles per tick** ({} tiles per second", tiles(r.shell_speed), r.shell_speed * 20 / 1000),
        format!("**less than** {} tiles apart", tiles(r.tank_radius + r.shell_radius)),
        format!("From tick {} ({})", thousands(r.zone_start as u64), at(r.zone_start)),
        format!("at tick {} ({}) and then stays", thousands(r.zone_end as u64), at(r.zone_end)),
        format!("loses **{} armour per tick**", r.zone_damage),
        format!("At the end of tick {}", thousands(r.max_ticks as u64 - 1)),
    ] {
        assert!(rules.contains(&phrase), "RULES.md lacks {phrase:?} (Rules::BB1)");
    }
    // the first draft's numbers, changed by the tuning, must be gone
    for stale in ["100 armour", "**20 ticks**", "tick 900", "1,500", "10 million", "500 million", "path between"] {
        assert!(!rules.contains(stale), "RULES.md still says {stale:?}");
    }
}

#[test]
fn api_and_tools_md_have_the_limits() {
    let l = Limits::BB1;
    let api = pack("API.md");
    for phrase in [
        format!("| Ops per tick | **{} million** |", thousands(l.tick_ops / 1_000_000)),
        format!("| **{} million** |", thousands(l.setup_ops / 1_000_000)),
        format!("({} million, {} million)", thousands(l.tick_ops * l.hard_num / l.hard_den / 1_000_000), thousands(l.setup_ops * l.hard_num / l.hard_den / 1_000_000)),
        format!("| Memory | {} MiB", JS_HEAP >> 20),
        format!("| Stack | {} MiB |", l.js_stack >> 20),
        format!("| Restarts | {} in a battle |", l.restarts),
        format!("at most {} KiB", l.source_bytes >> 10),
        "Running out of memory can't be caught".into(),
        "It sees `Date.now()` as 0".into(),
        "`Math.random` starts again from the seed".into(),
        "Unhandled promise rejections are silent".into(),
        "`setup`'s ops are not in `orders.csv`".into(),
    ] {
        assert!(api.contains(&phrase), "API.md lacks {phrase:?}");
    }
    let tools = pack("TOOLS.md");
    use battlebench::arena::{BATTLES_AT_ONCE, CHECK_TICKS, SERIES_MAX_MAPS, TICKS_PER_SECOND};
    for phrase in [
        format!("At most {BATTLES_AT_ONCE} battles at once"),
        format!("at most {} ticks a second", thousands(TICKS_PER_SECOND as u64)),
        format!("At most {SERIES_MAX_MAPS} maps in a `series`"),
        format!("and {CHECK_TICKS} ticks against `still`"),
    ] {
        assert!(tools.contains(&phrase), "TOOLS.md lacks {phrase:?}");
    }
    for bot in battlebench::house::HOUSE {
        assert!(tools.contains(&format!("| `{bot}` | ")), "TOOLS.md doesn't describe {bot}");
    }
    let record = pack("RECORD.md");
    assert!(record.contains("\"sandbox\":{\"tick_ops\":100000000,\"setup_ops\":2000000000"));
    assert!(record.contains(&guest_sha256()[..8]));
}

#[test]
fn tools_md_and_the_arena_help_list_the_house_bots_this_copy_has() {
    // HOUSE is made by build.rs from the bot files there: a public copy may have three of the six. The TOOLS.md a model
    // gets (the runner writes it into the side's workspace) and the arena's help list exactly those.
    use battlebench::house::HOUSE;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ladder = ["still", "wander", "rush", "strafe", "sniper", "hunter"];
    let present: Vec<&str> = ladder.into_iter().filter(|b| root.join(format!("js/house/{b}.js")).is_file()).collect();
    assert_eq!(HOUSE.to_vec(), present);
    let src = pack("TOOLS.md");
    let tools = battlebench::pack::tools_md(&src);
    for b in ladder {
        assert_eq!(tools.contains(&format!("| `{b}` | ")), HOUSE.contains(&b), "TOOLS.md and {b}");
    }
    let count = ["No", "One", "Two", "Three", "Four", "Five", "Six"][HOUSE.len()];
    assert!(tools.contains(&format!("\n{count} bot{}, written for v1.", if HOUSE.len() == 1 { "" } else { "s" })), "{tools}");
    if HOUSE.len() == 6 {
        assert_eq!(tools, src, "with every bot, TOOLS.md is as written");
    }
    let help = battlebench::arena::help();
    assert_eq!(help.lines().last().unwrap(), format!("house bots: {}", HOUSE.join(", ")), "{help}");
    for b in ladder.iter().filter(|b| !HOUSE.contains(b)) {
        assert!(!help.contains(b), "the help names {b}, which this copy doesn't have");
    }
}

#[test]
fn the_pack_has_no_house_code_and_the_files_of_design_4_3() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for f in ["TASK.md", "RULES.md", "API.md", "TOOLS.md", "RECORD.md", "example/tank.js", "tank.js"] {
        assert!(root.join("pack").join(f).is_file(), "pack/{f} is missing");
    }
    let mut lines = vec![];
    for e in std::fs::read_dir(root.join("js/house")).unwrap() {
        for l in std::fs::read_to_string(e.unwrap().path()).unwrap().lines() {
            if l.trim().len() >= 24 {
                lines.push(l.trim().to_string());
            }
        }
    }
    for e in std::fs::read_dir(root.join("pack")).unwrap().chain(std::fs::read_dir(root.join("pack/example")).unwrap()) {
        let p = e.unwrap().path();
        if p.is_file() {
            let text = std::fs::read_to_string(&p).unwrap();
            let found: Vec<_> = lines.iter().filter(|l| text.contains(l.as_str())).collect();
            assert!(found.is_empty(), "{} has house bot code: {found:?}", p.display());
        }
    }
    let ex = pack("example/tank.js");
    assert!(ex.lines().count() <= 30, "the example is about 25 lines (design 4.3)");
}

#[test]
fn the_example_plays_full_battles_against_still_and_wander() {
    let rules = Rules::BB1;
    let src = pack("example/tank.js");
    let mut shots = 0;
    for bot in ["still", "wander"] {
        for (map_seed, slot) in [(1u64, 0usize), (2, 1), (3, 0), (4, 1)] {
            let me: Box<dyn Controller> = Box::new(Script::new("js:example", src.as_bytes(), Limits::BB1));
            let them = controller(bot).unwrap().0;
            let ctrls = if slot == 0 { [me, them] } else { [them, me] };
            let rec = Battle::new(&rules, &generate(&rules, map_seed), ctrls, map_seed, 1, [0, 0]).run();
            let res = rec.result.as_ref().expect("the battle ended");
            assert!(res.ticks > 200, "{bot} map {map_seed}: a real battle");
            let mine: Vec<_> = rec.orders.iter().filter(|o| o.tank == slot).collect();
            assert_eq!(mine.len(), res.ticks as usize);
            assert!(mine.iter().all(|o| o.outcome == Outcome::Ok), "{bot} map {map_seed}: every tick ok");
            assert!(!rec.events.iter().any(|e| matches!(&e.ev, battlebench::engine::Ev::Warning { tank, .. } | battlebench::engine::Ev::Error { tank, .. } if *tank == slot)));
            shots += rec.shells.iter().filter(|s| s.owner == slot).count();
            // the record says what sandbox the battle ran in
            let s = summary_json(&rec, Pov::Neutral);
            assert!(s.contains(&format!("\"sandbox\":{}", Limits::BB1.to_json())), "{s}");
        }
    }
    assert!(shots > 20, "the example fires at what it sees ({shots} shots)");
}

#[test]
fn summary_json_carries_the_sandbox_and_the_guest_hash() {
    let sandbox_md = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sandbox.md")).unwrap();
    assert!(sandbox_md.contains(guest_sha256()), "sandbox.md lists the guest's SHA-256");
    let j: serde_json::Value = serde_json::from_str(&format!("{{\"sandbox\":{}}}", Limits::BB1.to_json())).unwrap();
    assert_eq!(j["sandbox"]["tick_ops"], 100_000_000u64);
    assert_eq!(j["sandbox"]["setup_ops"], 2_000_000_000u64);
    assert_eq!(j["sandbox"]["js_heap_bytes"], 64u64 << 20);
    assert_eq!(j["sandbox"]["js_stack_bytes"], 1u64 << 20);
    assert_eq!(j["sandbox"]["guest_sha256"], guest_sha256());
}

#[test]
fn task_md_and_the_fixed_messages_say_the_deals_numbers() {
    // pack/TASK.md (design 4.9) and prompts/check-failed.txt tell the model its limits in words, filled from the deal
    // the runner enforces (runner::deal_words). Every deal in deals/ fills them completely, and says its own numbers.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let words = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    // whole minutes in a real deal; a test deal's seconds come out as tenths of a minute
    let min = |s: f64| if s % 60.0 == 0.0 { format!("{} minutes", s / 60.0) } else { format!("{:.1} minutes", s / 60.0) };
    let usd = |d: f64| if d.fract() == 0.0 { format!("${d:.0}") } else { format!("${d:.2}") };
    let template = pack("TASK.md");
    let check_t = std::fs::read_to_string(root.join("prompts/check-failed.txt")).unwrap();
    let mut names = vec![];
    for e in std::fs::read_dir(root.join("deals")).unwrap() {
        let f = e.unwrap().path();
        let deal = Deal::load(&f).unwrap();
        let v = &deal.raw;
        let n = |p: &str| v.pointer(p).and_then(|v| v.as_f64()).unwrap_or_else(|| panic!("{} has no {p}", f.display()));
        if !deal.test {
            for p in ["/build/time_s", "/break/time_s", "/retry/time_s"] {
                assert_eq!(n(p) % 60.0, 0.0, "{}: {p} is not whole minutes", f.display());
            }
        }
        let filled = fill(&template, &deal_words(&deal));
        assert!(!filled.contains('{') && !filled.contains('}'), "{}: TASK.md has a field the deal doesn't fill:\n{filled}", f.display());
        // the filled file reads like the template: no line runs past the width the rest of the file keeps
        if let Some(l) = filled.lines().find(|l| l.chars().count() > 120 && !l.starts_with("<!--")) {
            panic!("{}: TASK.md has a long line once filled: {l}", f.display());
        }
        let task = filled.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(task.contains("The other agent cannot read it: each side has its own workspace."), "TASK.md doesn't say the notes are private ({})", f.display());
        let rounds = n("/rounds") as usize;
        for want in [
            format!("The match has {} rounds, and all of them are played", words[rounds]),
            format!("This phase has a limit of {} and {}.", min(n("/build/time_s")), usd(n("/build/usd"))),
            format!("Each break has a limit of {} and {}.", min(n("/break/time_s")), usd(n("/break/usd"))),
            format!("you get one message and {} to fix it", min(n("/retry/time_s"))),
        ] {
            assert!(task.contains(&want), "TASK.md doesn't say {want:?} ({})", f.display());
        }
        let mut vals = deal_words(&deal);
        vals.push(("error", "x".into()));
        let check = fill(&check_t, &vals);
        assert!(check.contains(&format!("You have {} to fix it", min(n("/retry/time_s")))) && !check.contains('{'), "{check}");
        names.push(deal.name.clone());
    }
    names.sort();
    assert_eq!(names, ["bb1", "smoke", "test"]);
    // the break message fills its limits from the deal, and the runner fills the rounds too: nothing else to tie
    let brk = std::fs::read_to_string(root.join("prompts/break.txt")).unwrap();
    assert!(brk.contains("{minutes} minutes and ${usd}"), "{brk}");
    // the design's numbers (4.1, 4.5): 60 min and $15, 15 min and $4, 5 rounds; bb1's text as the model reads it
    let bb1 = Deal::load(&root.join("deals/bb1.json")).unwrap();
    assert_eq!((bb1.build, bb1.brk, bb1.rounds), ((3600.0, 15.0), (900.0, 4.0), 5));
    let task = fill(&template, &deal_words(&bb1)).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(task.contains("The match has five rounds") && task.contains("a limit of 60 minutes and $15. Each break has a limit of 15 minutes and $4."), "{task}");
    // the smoke deal (design 8.2's smoke match): small, and still a real deal (not a test deal)
    let smoke = Deal::load(&root.join("deals/smoke.json")).unwrap();
    assert!(!smoke.test && smoke.build.1 + (smoke.rounds - 1) as f64 * smoke.brk.1 < 1.0, "a side spends at most under $1");
    let task = fill(&template, &deal_words(&smoke)).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(task.contains("The match has three rounds") && task.contains("a limit of 20 minutes and $0.50. Each break has a limit of 5 minutes and $0.15."), "{task}");
}

#[test]
fn tools_md_names_only_commands_the_workbench_image_has() {
    // pack/TOOLS.md "Your shell" lists the commands of the model's box. Each must be in the workbench image: in its
    // folders when it is built (workbench/build.sh), else in its committed VERSIONS.txt. Nothing else is promised:
    // no network tool, no package manager, no esbuild (design 4.3 named it; the image has tsc for TypeScript).
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tools = pack("TOOLS.md");
    let task = pack("TASK.md");
    let shell = tools.split("## Your shell").nth(1).unwrap().split("\n## ").next().unwrap();
    let named: Vec<&str> = shell.split('`').skip(1).step_by(2).filter(|c| !matches!(*c, "arena" | "budget" | "tank.js")).collect();
    assert!(named.len() >= 20 && named.contains(&"node") && named.contains(&"tsc"), "{named:?}");
    let versions = std::fs::read_to_string(root.join("workbench/VERSIONS.txt")).unwrap();
    let image = root.join("workbench/rootfs");
    for c in &named {
        if image.join("usr/bin/bash").exists() {
            let there = ["usr/bin", "usr/local/bin"].iter().any(|d| std::fs::symlink_metadata(image.join(d).join(c)).is_ok());
            assert!(there, "TOOLS.md names `{c}`, which the workbench image doesn't have");
        } else {
            let pkg = match *c {
                "ls" | "cat" | "head" | "sort" => "coreutils",
                "awk" => "gawk",
                "find" => "findutils",
                "diff" => "diffutils",
                "ps" | "top" => "procps-ng",
                "rg" => "ripgrep",
                "python3" => "python",
                "tsc" => "typescript",
                c => c,
            };
            assert!(versions.contains(&format!(" {pkg}")), "TOOLS.md names `{c}`, which workbench/VERSIONS.txt doesn't list");
        }
    }
    for text in [&tools, &task] {
        for never in ["esbuild", "npm", "curl", "wget", "pip", "internet access"] {
            assert!(!text.contains(never), "the pack promises {never:?}");
        }
    }
    assert!(versions.contains("curl                 (none") && versions.contains("pacman               (none"));
}

#[test]
fn tools_md_promises_tsc_only_to_a_box_that_has_it() {
    let src = pack("TOOLS.md");
    let line = src.lines().find(|l| l.starts_with("- `tsc`")).expect("TOOLS.md lists tsc");
    assert_eq!(battlebench::pack::tools_md_for(&src, true), battlebench::pack::tools_md(&src));
    let without = battlebench::pack::tools_md_for(&src, false);
    assert!(!without.contains("tsc") && !without.contains("TypeScript"), "{without}");
    assert_eq!(without.len() + line.len() + 1, battlebench::pack::tools_md_for(&src, true).len(), "only that line is gone");
    assert!(without.contains("- `python3` (Python 3.14), with no extra packages\n\n## The house bots"), "{without}");
}

#[test]
fn the_environment_says_what_the_match_ran_on() {
    use battlebench::pack::{box_has, environment};
    use serde_json::json;
    let caps = json!({"how": "systemd", "asked": "systemd", "cpu_quota_pct": 400, "memory_max": "4G", "threads": 4});
    let e = environment(Some("5a577196a798e5bb"), true, &caps);
    assert_eq!(e["words"], "workbench image 5a577196a798e5bb · tsc · arena caps systemd (400% CPU, 4G memory, 4 threads)");
    assert_eq!((e["system"].as_str(), e["tsc"].as_bool(), e["arena_caps"].as_str()), (Some("workbench image"), Some(true), Some("systemd")));
    // the fallbacks are said: no image, no tsc, caps asked for and not given
    let none = json!({"how": "none", "asked": "systemd", "cpu_quota_pct": 400, "memory_max": "4G", "threads": 4});
    let e = environment(None, false, &none);
    assert_eq!(e["words"], "host /usr (no workbench image) · no tsc · no arena caps (systemd was asked for and not available)");
    assert!(e["image"].is_null());
    // caps asked for none are not a fallback
    let off = json!({"how": "none", "asked": "none", "cpu_quota_pct": 400, "memory_max": "4G", "threads": 4});
    assert!(environment(None, true, &off)["words"].as_str().unwrap().ends_with("no arena caps (asked for none)"));
    // box_has: an image's usr/bin and usr/local/bin (a link counts: `tsc` is a script there), nothing else
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-pack-environment");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("usr/bin")).unwrap();
    std::fs::create_dir_all(dir.join("usr/local/bin")).unwrap();
    std::fs::write(dir.join("usr/bin/bash"), "").unwrap();
    assert!(box_has(Some(&dir), "bash") && !box_has(Some(&dir), "tsc"));
    std::fs::write(dir.join("usr/local/bin/tsc"), "").unwrap();
    assert!(box_has(Some(&dir), "tsc"));
    assert!(box_has(None, "sh"), "no image: the host's /usr");
}

#[test]
fn a_box_can_run_a_command_only_when_it_is_inside_the_box() {
    use battlebench::pack::box_can_run;
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-pack-box-can-run");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("usr/bin")).unwrap();
    std::fs::create_dir_all(dir.join("usr/local/bin")).unwrap();
    std::fs::create_dir_all(dir.join("usr/lib/node")).unwrap();
    std::fs::create_dir_all(dir.join("manager/bin")).unwrap();
    let file = |p: &str, mode: u32| {
        std::fs::write(dir.join(p), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(dir.join(p), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    assert!(!box_can_run(Some(&dir), "node"), "an image with no node");
    // a file that can't be run is not a command
    file("usr/bin/node", 0o644);
    assert!(!box_can_run(Some(&dir), "node"), "no x bit");
    file("usr/bin/node", 0o755);
    assert!(box_can_run(Some(&dir), "node") && !box_can_run(Some(&dir), "tsc"));
    std::fs::remove_file(dir.join("usr/bin/node")).unwrap();
    file("usr/local/bin/node", 0o755);
    assert!(box_can_run(Some(&dir), "node"), "usr/local/bin counts");
    // a link inside the image counts, absolute (read in the box's root) or relative
    std::fs::remove_file(dir.join("usr/local/bin/node")).unwrap();
    file("usr/lib/node/node", 0o755);
    symlink("/usr/lib/node/node", dir.join("usr/bin/node")).unwrap();
    assert!(box_can_run(Some(&dir), "node"), "an absolute link to the image's own /usr");
    std::fs::remove_file(dir.join("usr/bin/node")).unwrap();
    symlink("../lib/node/node", dir.join("usr/bin/node")).unwrap();
    assert!(box_can_run(Some(&dir), "node"), "a relative link");
    // a link out of /usr is a node the box can't see (a version manager's shim in the user's home folder): the host
    // has the file, the box does not
    file("manager/bin/node", 0o755);
    std::fs::remove_file(dir.join("usr/bin/node")).unwrap();
    symlink("/manager/bin/node", dir.join("usr/bin/node")).unwrap();
    assert!(!box_can_run(Some(&dir), "node"), "a link out of /usr");
    std::fs::remove_file(dir.join("usr/bin/node")).unwrap();
    symlink("../../manager/bin/node", dir.join("usr/bin/node")).unwrap();
    assert!(!box_can_run(Some(&dir), "node"), "a relative link out of usr");
    std::fs::remove_file(dir.join("usr/bin/node")).unwrap();
    symlink("node-gone", dir.join("usr/bin/node")).unwrap();
    assert!(!box_can_run(Some(&dir), "node"), "a link to nothing");
    std::fs::remove_file(dir.join("usr/bin/node")).unwrap();
    symlink("node", dir.join("usr/bin/node")).unwrap();
    assert!(!box_can_run(Some(&dir), "node"), "a link to itself ends");
    assert!(box_can_run(None, "sh"), "no image: the host's /usr");
}

#[test]
fn record_md_counts_the_lines_of_a_battles_summary_and_names_the_round_summarys_match_line() {
    let record = pack("RECORD.md");
    let row = record.lines().find(|l| l.starts_with("| `summary.md` |")).expect("a battle's summary.md row");
    assert!(row.contains("Five lines:"), "{row}");
    // "Five lines" lists five things: the lines are separated by semicolons before the sentences on line 5
    let list = row.split("Five lines:").nth(1).unwrap().split(". ").next().unwrap();
    assert_eq!(list.split(';').count(), 5, "five lines, five items: {list}");
    let round = record.lines().find(|l| l.starts_with("| `rounds/k/summary.md` |")).expect("the round's summary.md row");
    assert!(round.contains("`Match:` line"), "{round}");
}

#[test]
fn the_bb1_deal_keeps_its_hash_so_new_matches_join_the_played_experiment() {
    // The season groups matches by experiment: the deal's name, the pack's id and a hash of the deal (season.rs,
    // `experiment_key`). A field added to deals/bb1.json changes the hash, and every later match would be a new
    // experiment apart from the ones already played. The box's caps are the host's settings (`box`), not the deal's.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let deal: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("deals/bb1.json")).unwrap()).unwrap();
    // 881cc0df: the hash every bb1 match with three battles a round recorded
    assert_eq!(battlebench::season::deal_hash(&deal).as_deref(), Some("881cc0df"), "deals/bb1.json changed its hash");
    assert!(deal.get("disk_bytes").is_none(), "the disk cap is a setting (box.disk_bytes), not a deal field");
}
