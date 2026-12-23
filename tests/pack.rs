//! The pack: RULES.md, API.md and TOOLS.md carry the numbers of Rules::BB1 and
//! Limits::BB1 (a test fails when one differs), the example script as shipped plays full battles against `still` and
//! `wander`, no house bot code is in the pack, and summary.json carries the sandbox limits and the guest's hash.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::Value;

use battlebench::api::{Controller, EnemyView, Game, Happening, MeView, Outcome, ShellView, View};
use battlebench::engine::{Battle, Ev, Record};
use battlebench::fmt::clock;
use battlebench::map::generate;
use battlebench::pack::{numbers_table, thousands};
use battlebench::record::{event_json, files, map_json_of, summary_json, Pov};
use battlebench::rules::Rules;
use battlebench::runner::{deal_words, fill, Deal};
use battlebench::sandbox::{controller, game_json, guest_sha256, view_json, Limits, Script, JS_HEAP};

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
        format!("may hold {} GiB and 100,000 files and folders", battlebench::boxes::DISK_BYTES >> 30),
    ] {
        assert!(tools.contains(&phrase), "TOOLS.md lacks {phrase:?}");
    }
    let runner = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/runner.rs")).unwrap();
    assert!(runner.contains("DISK_WALK_MAX: u32 = 100_000;"), "TOOLS.md says 100,000 files and folders");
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

/// A document as one line of words, to look for a sentence wherever its lines break.
fn words(doc: &str) -> String {
    pack(doc).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What API.md says of scripts that hurt themselves, by small scripts that do.
#[test]
fn api_md_says_which_scripts_lose_their_vm() {
    let rules = Rules::BB1;
    let map = generate(&rules, 3);
    let (me_start, enemy_start) = (map.starts[0], map.starts[1]);
    let game = Game { rules, map, side: "west", me_start, enemy_start, round: 1, score: [0, 0], seed: 1 };
    let view = |tick| View {
        tick,
        me: MeView { x: me_start.0, y: me_start.1, hull: 0, speed: 0, turret: 0, armour: 140, reload: 0 },
        enemy: None,
        shells: vec![],
        zone: [0, 0, 40_000, 24_000],
        ops: 0,
        last: vec![],
    };
    // the outcomes of `setup` and of the first two ticks
    let run = |src: &str| {
        let mut s = Script::new("test", src.as_bytes(), Limits::BB1);
        [s.setup(&game).outcome, s.tick(&view(0)).outcome, s.tick(&view(1)).outcome]
    };
    let copies = |n: u32| format!("const a = Array.from({{ length: {n} }}, (_, i) => i); let b; function copies() {{ for (;;) b = a.slice(); }}");
    use Outcome::{Error, Ok, OutOfOps, Restart};
    let api = words("API.md");
    for (says, src, want) in [
        ("Globals stay, with everything the tick had already written into them", "let n = 0; function tick() { for (;;) n++; }".to_string(), [Ok, OutOfOps, OutOfOps]),
        ("A loop that copies or searches arrays again and again (`slice`, `[...a]`, `indexOf`, `JSON.stringify`) can too", copies(960) + " function tick() { copies(); }", [Ok, Restart, Restart]),
        ("`tick` isn't called: each new VM runs into the same stop", copies(20_000) + " function setup() { copies(); } function tick() { return {}; }", [Restart, Restart, Restart]),
        ("in `tick`, and about 100,000 in `setup`", copies(960) + " function setup() { copies(); } function tick() { return {}; }", [OutOfOps, Ok, Ok]),
        ("and `setup` is never called, without a message", "const setup = () => { throw new Error('called'); }; function tick() { return {}; }".into(), [Ok, Ok, Ok]),
        ("With a top-level `const` or `let` instead, `tick` fails every tick", "const tick = () => ({});".into(), [Ok, Error, Error]),
        ("A value that can't be written so (an object that contains itself, a BigInt in an object, a Symbol) throws", "function tick() { const o = {}; o.o = o; console.log(o); return {}; }".into(), [Ok, Error, Error]),
    ] {
        assert!(api.contains(says), "API.md lacks {says:?}");
        assert_eq!(run(&src), want, "{says}");
    }
}

/// What TOOLS.md says of the ghost: with the same orders the battle is the same until the enemy was stopped.
#[test]
fn a_ghost_repeats_the_battle_until_the_enemy_was_stopped() {
    let says = "the practice battle is the same up to the first tick in which the enemy was stopped by a wall or by your tank";
    assert!(words("TOOLS.md").contains(says), "TOOLS.md lacks {says:?}");
    let rules = Rules::BB1;
    let src = pack("example/tank.js");
    let me = || -> Box<dyn Controller> { Box::new(Script::new("js:example", src.as_bytes(), Limits::BB1)) };
    let (mut whole, mut stopped) = (0, 0);
    for seed in 1..=8u64 {
        for bot in ["wander", "rush"] {
            let map = generate(&rules, seed);
            let real = Battle::new(&rules, &map, [me(), controller(bot).unwrap().0], seed, 1, [0, 0]).run();
            let of = |rec: &Record| files(rec, Pov::Side(0)).into_iter().find(|(name, _)| *name == "ticks.csv").unwrap().1;
            let ghost = battlebench::ghost::Ghost::from_replay(&json(&files(&real, Pov::Side(0)).into_iter().find(|(name, _)| *name == "replay.json").unwrap().1)).unwrap();
            let again = Battle::new(&rules, &map, [me(), Box::new(ghost)], seed, 1, [0, 0]).run();
            let stop = real.events.iter().find(|e| matches!(e.ev, Ev::Bump { tank: 1, .. })).map(|e| e.tick);
            // a header, then two rows a tick
            let rows = stop.map_or(usize::MAX, |t| 1 + 2 * t as usize);
            let (a, b) = (of(&real), of(&again));
            assert!(a.lines().take(rows).eq(b.lines().take(rows)), "{bot} on map {seed}: the ghost left the battle before {stop:?}");
            if stop.is_some() { stopped += 1 } else { whole += 1 }
        }
    }
    assert!(whole > 0 && stopped > 0, "both cases were played: {whole} without a stop, {stopped} with one");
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
        // the stall rule is a fixed number in the text: the same in every deal for a real match
        if !deal.test {
            let want = format!("stopped after {} without a sign of work", min(n("/stall_s")));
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
    let named: Vec<&str> = shell.split('`').skip(1).step_by(2).filter(|c| !matches!(*c, "arena" | "budget" | "tank.js" | "/tmp")).collect();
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
    assert!(without.contains("- `python3` (Python 3.14), with no extra packages\n\nYour workspace and your home folder"), "{without}");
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

// ---- The pack's words against the engine: what a format is, which fields there are, and the example lines. ----

/// The lines of the first fenced block after `mark`.
fn block(doc: &str, mark: &str) -> Vec<String> {
    let (_, rest) = doc.split_once(mark).unwrap_or_else(|| panic!("the document has no {mark:?}"));
    rest.lines().skip_while(|l| !l.starts_with("```")).skip(1).take_while(|l| !l.starts_with("```")).map(String::from).collect()
}

/// The names in documented JavaScript: comments and strings are left out.
fn names(js: &str) -> BTreeSet<String> {
    let bare = js.lines().map(|l| l.split("//").next().unwrap().split('"').step_by(2).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" ");
    let words = bare.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()));
    words.map(String::from).collect()
}

/// Every key of a JSON value, at any depth.
fn keys(v: &Value) -> BTreeSet<String> {
    match v {
        Value::Object(o) => o.iter().flat_map(|(k, v)| std::iter::once(k.clone()).chain(keys(v))).collect(),
        Value::Array(a) => a.iter().flat_map(keys).collect(),
        _ => BTreeSet::new(),
    }
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e} in: {text}"))
}

fn set(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// The game as `setup` gets it, on a practice map.
fn game_on(seed: u64) -> Game {
    let rules = Rules::BB1;
    let map = generate(&rules, seed);
    Game { side: "west", me_start: map.starts[0], enemy_start: map.starts[1], round: 1, score: [0, 0], seed: 1, rules, map }
}

/// The tiles of a list of rectangles, read the way the document says: "as rectangles [x, y, w, h]".
fn rect_tiles(doc: &str, rects: &Value) -> BTreeSet<(i64, i64)> {
    let said = doc.split_once("as rectangles").expect("the document says what a rectangle is").1;
    let said = said.split_once('[').unwrap().1.split_once(']').unwrap().0;
    let four: Vec<&str> = said.split(',').map(str::trim).collect();
    let mut tiles = BTreeSet::new();
    for r in rects.as_array().unwrap() {
        let [a, b, c, d] = std::array::from_fn(|i| r[i].as_i64().unwrap());
        let (x_end, y_end) = match four[..] {
            ["x", "y", "w", "h"] => (a + c, b + d),
            ["x1", "y1", "x2", "y2"] => (c, d),
            _ => panic!("a rectangle is [{said}]?"),
        };
        for tile in (a..x_end).flat_map(|x| (b..y_end).map(move |y| (x, y))) {
            assert!(tiles.insert(tile), "two rectangles share the tile {tile:?}");
        }
    }
    tiles
}

#[test]
fn the_walls_are_where_the_pack_says_they_are() {
    // The v0.9.0 text named a rectangle's numbers [x1, y1, x2, y2]; the engine gives [x, y, w, h]. A script that
    // believed the text missed most walls and saw others that aren't there.
    let sandbox_md = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sandbox.md")).unwrap();
    let (api, record) = (pack("API.md"), pack("RECORD.md"));
    for seed in 1..=40 {
        let g = game_on(seed);
        let (game, map) = (json(&game_json(&g)), json(&map_json_of(&g.map, "{}")));
        for (name, doc, rows, rects) in [
            ("API.md", &api, &game["walls"], &game["rects"]),
            ("sandbox.md", &sandbox_md, &game["walls"], &game["rects"]),
            ("RECORD.md", &record, &map["rows"], &map["rects"]),
        ] {
            let mut walls = BTreeSet::new();
            for (y, row) in rows.as_array().unwrap().iter().enumerate() {
                walls.extend(row.as_str().unwrap().chars().enumerate().filter(|(_, c)| *c == '#').map(|(x, _)| (x as i64, y as i64)));
            }
            assert!(rect_tiles(doc, rects) == walls, "practice map {seed}: the rectangles, read as {name} says, are not the walls");
        }
    }
    // the example in API.md is a real map's
    let g = json(&game_json(&game_on(8)));
    let said = block(&api, "## `setup(game)`").join("\n");
    assert!(said.contains(&format!("walls: [{}, ...]", g["walls"][0])), "{said}");
    assert!(said.replace(", ", ",").contains(&format!("rects: [{},...]", g["rects"][0])), "{said}");
}

#[test]
fn api_md_names_the_fields_a_script_gets_and_no_others() {
    let api = pack("API.md");
    let mut want = keys(&json(&game_json(&game_on(8))));
    want.extend(set(&["game", "x1", "y1", "x2", "y2"])); // the block's own name, and the corners in zone_final
    assert_eq!(names(&block(&api, "## `setup(game)`").join("\n")), want);

    let view = View {
        tick: 900,
        me: MeView { x: 1, y: 2, hull: 3, speed: 4, turret: 5, armour: 6, reload: 7 },
        enemy: Some(EnemyView { x: 1, y: 2, hull: 3, speed: 4, turret: 5, armour: 6 }),
        shells: vec![ShellView { x: 1, y: 2, heading: 3, mine: true }],
        zone: Rules::BB1.zone_at(899),
        ops: 1,
        last: vec![
            Happening::Hit { damage: 1, heading: 2 },
            Happening::ShellHit,
            Happening::ShellBurst { x: 1, y: 2 },
            Happening::StoppedByWall,
            Happening::StoppedByTank,
            Happening::Zone { damage: 1 },
            Happening::ScriptFailed,
        ],
    };
    let view = json(&view_json(&view));
    let said = block(&api, "## `tick(view)`");
    let mut want = keys(&view);
    want.extend(set(&["view", "null"]));
    assert_eq!(names(&said.join("\n")), want);
    for h in view["last"].as_array().unwrap() {
        let line = said.iter().find(|l| l.contains(&format!("{{type: {}", h["type"]))).unwrap_or_else(|| panic!("API.md lacks {h}"));
        assert_eq!(names(line), keys(h), "{line}");
    }
}

#[test]
fn record_md_names_the_events_with_their_fields() {
    let doc = pack("RECORD.md");
    let section = doc.split_once("## `events.jsonl`").unwrap().1.split_once("\n## ").unwrap().0;
    let rows: Vec<Vec<&str>> = section.lines().filter(|l| l.starts_with("| `") && !l.starts_with("| `type`")).map(|l| l.split('|').collect()).collect();
    let evs = [
        Ev::Fired { tank: 0, shell: 1, x: 2, y: 3, heading: 4 },
        Ev::Hit { tank: 1, by: 0, shell: 1, x: 2, y: 3, heading: 4, damage: 5, armour: 6 },
        Ev::Burst { tank: 0, shell: 1, x: 2, y: 3 },
        Ev::Bump { tank: 0, by: "wall" },
        Ev::Sight { seen: true },
        Ev::Sight { seen: false },
        Ev::Zone { tank: 0, damage: 1, armour: 2 },
        Ev::Error { tank: 0, outcome: Outcome::Error, message: "m".into() },
        Ev::Warning { tank: 0, message: "m".into() },
        Ev::Destroyed { tank: 1 },
        Ev::End { winner: Some(0), how: "time", armour: [2, 1], margin: 1 },
    ];
    let mut kinds = BTreeSet::new();
    for ev in &evs {
        let j = json(&event_json(7, ev, Pov::Side(0)));
        let kind = format!("`{}`", j["type"].as_str().unwrap());
        let row = rows.iter().find(|r| r[1].contains(&kind)).unwrap_or_else(|| panic!("RECORD.md lacks {kind}"));
        // what stands in brackets is a remark: `by` (`wall` or `tank`)
        let bare: String = row[2].split('(').map(|p| p.split_once(')').map_or(p, |(_, after)| after)).collect();
        let said: BTreeSet<String> = bare.split('`').skip(1).step_by(2).map(String::from).collect();
        let want: BTreeSet<String> = j.as_object().unwrap().keys().filter(|k| !matches!(k.as_str(), "tick" | "type")).cloned().collect();
        assert_eq!(said, want, "{kind}");
        kinds.insert(kind);
    }
    let said: BTreeSet<String> = rows.iter().flat_map(|r| r[1].split(',').map(|k| k.trim().to_string())).collect();
    assert_eq!(said, kinds);
}

/// The battle of the documents' examples: the example script, as west, against `wander` on practice map 8,
/// written as battle 2 of round 3 of a match.
fn example_battle() -> Record {
    let rules = Rules::BB1;
    let me: Box<dyn Controller> = Box::new(Script::new("js:example", pack("example/tank.js").as_bytes(), Limits::BB1));
    let mut rec = Battle::new(&rules, &generate(&rules, 8), [me, controller("wander").unwrap().0], 8, 3, [1, 1]).run();
    (rec.meta.rounds, rec.meta.battle, rec.meta.battles) = (5, 2, 3);
    rec
}

#[test]
fn the_examples_in_the_documents_are_lines_of_a_real_battle() {
    let doc = pack("RECORD.md");
    let real: BTreeMap<String, String> = files(&example_battle(), Pov::Side(0)).into_iter().collect();
    for name in real.keys() {
        assert!(doc.contains(&format!("\n| `{name}` | ")), "RECORD.md's list of files lacks {name}");
    }
    for (name, mark) in [
        ("ticks.csv", "## `ticks.csv`"),
        ("shells.csv", "## `shells.csv`"),
        ("orders.csv", "## `orders.csv`"),
        ("my-log.txt", "## `my-log.txt` and `my-marks.csv`"),
        ("my-marks.csv", "from 3.5 6.5\n```"), // the block after the log's
    ] {
        let said = block(&doc, mark);
        if name != "my-log.txt" {
            assert_eq!(Some(said[0].as_str()), real[name].lines().next(), "{name}'s columns");
        }
        for l in &said {
            assert!(real[name].lines().any(|r| r == l), "{name} has no line {l:?}");
        }
    }
    // DESIGN.md 4.4 shows lines of two of the files
    let design = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("DESIGN.md")).unwrap();
    let said = block(&design, "`ticks.csv`; what it decided is not.");
    assert!(said.iter().any(|l| l.contains("ticks.csv")) && said.iter().any(|l| l.contains("events.jsonl")), "{said:?}");
    let mut name = "";
    for l in &said {
        match l.strip_prefix("# rounds/3/2/") {
            Some(file) => name = file,
            None => assert!(real[name].lines().any(|r| r == l), "DESIGN.md: {name} has no line {l:?}"),
        }
    }
    // summary.json, whole: only its line breaks, the long hash and the canary's text are different in the document
    let said: String = block(&doc, "## `summary.json`").iter().map(|l| l.trim_start()).collect();
    let hash = guest_sha256();
    let canary = format!("\"canary\":{}", json(&real["summary.json"])["canary"]);
    assert_eq!(said, real["summary.json"].trim_end().replace(&hash[8..], "…").replace(&canary, "\"canary\":\"…\""));
    // map.json, each line up to its ", ..."
    for l in block(&doc, "## `map.json`") {
        let part = l.trim_start().split(", ...").next().unwrap().to_string();
        assert!(real["map.json"].contains(&part), "map.json has no {part:?}");
    }
    // replay.json's top level
    let said = doc.split_once("## `replay.json`").unwrap().1.split_once("}`").unwrap().0;
    let said: BTreeSet<String> = said.split('"').skip(1).step_by(2).filter(|w| !matches!(*w, "me" | "enemy")).map(String::from).collect();
    let replay = json(&real["replay.json"]);
    assert_eq!(said, replay.as_object().unwrap().keys().cloned().collect());
    // the picture of `arena show`: its head and first rows, then the legend
    let shown = battlebench::show::show_value(&replay, 884, 884, 1).unwrap();
    let said = block(&pack("TOOLS.md"), "In your side's view:");
    let cut = said.iter().position(|l| l == " ...").unwrap();
    assert!(cut >= 5, "{said:?}");
    for (a, b) in said[..cut].iter().zip(shown.lines()) {
        assert_eq!(a, b.trim_end());
    }
    assert_eq!(said.last().map(String::as_str), shown.lines().last());
    // and in DESIGN.md 4.6: some of its rows, in order
    let said = block(&design, "The text picture is how a model");
    let mut rows = shown.lines().map(str::trim_end);
    for l in said.iter().filter(|l| !l.starts_with("$ arena show") && !l.starts_with("   (rows cut")) {
        assert!(rows.any(|r| r == l), "DESIGN.md: `arena show` has no line {l:?} there");
    }
}
