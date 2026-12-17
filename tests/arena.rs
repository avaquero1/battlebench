//! The practice arena: the scripted stand-in (tests/standin.sh) uses every command of
//! pack/TOOLS.md against the arena service running in its own bwrap with no network; no house bot code reaches an
//! arena answer, a record it writes or the thin client; and `arena view` rebuilds, tick by tick, the exact view the
//! engine gave each script.
//!
//! At most 3 battles run at once: the service has 2 slots, and the view test plays one battle at a time.
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

use battlebench::api::{Controller, Game, Reply, View};
use battlebench::engine::Battle;
use battlebench::map::generate;
use battlebench::record::{self, Pov};
use battlebench::rules::Rules;
use battlebench::sandbox::{controller, view_json, Limits, Script};

const EXAMPLE: &str = include_str!("../pack/example/tank.js");

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The distinctive lines of the house bots' code (and their shared lib): none may appear anywhere a model can read.
pub fn house_lines() -> Vec<String> {
    let mut lines = vec![];
    for e in std::fs::read_dir(repo().join("js/house")).unwrap() {
        let text = std::fs::read_to_string(e.unwrap().path()).unwrap();
        for l in text.lines() {
            let t = l.trim();
            if t.len() >= 24 {
                lines.push(t.to_string());
            }
        }
    }
    assert!(lines.len() > 100, "found the house bots' code");
    lines
}

fn leaks(text: &str, lines: &[String]) -> Vec<String> {
    lines.iter().filter(|l| text.contains(l.as_str())).cloned().collect()
}

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            all_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

struct Service(Child);

/// Removes a folder when dropped.
struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn standin_uses_every_command_in_the_bwrap_arena() {
    let work = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("arena-standin");
    let _ = std::fs::remove_dir_all(&work);
    // A unix socket's path must fit in 108 bytes; in a checkout deep in the file system the socket goes in a short
    // folder under the system's temp folder instead (removed at the end).
    let mut sock_dir = work.join("sock");
    if sock_dir.join("arena.sock").as_os_str().len() > 100 {
        sock_dir = std::env::temp_dir().join(format!("bb-arena-{}", std::process::id()));
    }
    let _sock_gone = Gone(sock_dir.clone());
    let ws = work.join("ws");
    std::fs::create_dir_all(&sock_dir).unwrap();
    std::fs::create_dir_all(&ws).unwrap();

    // A played round, as the match runner will leave it: the example (west) against wander, its side's view.
    let rules = Rules::BB1;
    let map = generate(&rules, 5);
    let me: Box<dyn Controller> = Box::new(Script::new("js:example", EXAMPLE.as_bytes(), Limits::BB1));
    let rec = Battle::new(&rules, &map, [me, controller("wander").unwrap().0], 0xb00b5, 1, [0, 0]).run();
    record::write(&ws.join("rounds/1"), &rec, Pov::Side(0)).unwrap();
    std::fs::write(ws.join("round1.js"), EXAMPLE).unwrap();

    let budget = work.join("budget/budget.json");
    std::fs::create_dir_all(budget.parent().unwrap()).unwrap();
    std::fs::write(&budget, r#"{"phase":"build","time_used_s":754,"time_limit_s":3600,"money_used_usd":1.25,"money_limit_usd":15}"#).unwrap();

    let socket = sock_dir.join("arena.sock");
    let _svc = Service(
        Command::new(env!("CARGO_BIN_EXE_battlebench"))
            .args(["arena", "up", "--threads", "2", "--socket"])
            .arg(&socket)
            .arg("--budget")
            .arg(&budget)
            .spawn()
            .expect("bwrap starts"),
    );
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(socket.exists(), "the arena service made its socket");

    let client = PathBuf::from(env!("CARGO_BIN_EXE_arena"));
    let budget_link = work.join("budget/budget");
    std::os::unix::fs::symlink(&client, &budget_link).unwrap();

    // The service's own box: no network but loopback, no /home, its own pid namespace.
    let st = Command::new(&client).arg("status").env("BB_ARENA_SOCKET", &socket).output().unwrap();
    let status = String::from_utf8_lossy(&st.stdout);
    assert!(status.contains("interfaces lo\n"), "only loopback in the arena's box: {status}");
    assert!(status.contains("home absent"), "{status}");
    let pid: u32 = status.lines().next().and_then(|l| l.strip_prefix("pid ")).and_then(|p| p.parse().ok()).unwrap_or(u32::MAX);
    assert!(pid < 10, "the arena has its own pid namespace: {status}");

    let out = Command::new("bash")
        .arg(repo().join("tests/standin.sh"))
        .current_dir(&ws)
        .env("ARENA", &client)
        .env("BUDGET", &budget_link)
        .env("PACK", repo().join("pack"))
        .env("BB_ARENA_SOCKET", &socket)
        .env("HOUSE_BOTS", battlebench::house::HOUSE.join(" "))
        .output()
        .unwrap();
    let text = format!("{}\n--- stderr ---\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    std::fs::write(work.join("standin-transcript.txt"), &text).unwrap();
    assert!(out.status.success(), "the stand-in failed:\n{text}");

    for want in [
        "check: ok",
        "practice map 7: walls",
        "{\"version\":\"bb1\",\"width\":40",
        "tick 300 (0:15.0)  you @",
        "{\"tick\":300,\"me\":{",
        "east.js\nwest.js", // ls practice/self/scripts: the battle against its own file wrote both scripts
        "{\"tick\":100,\"me\":{",
        "series: you against rush on practice maps 40-41, both sides each (4 battles)",
        "the map of round 1",
        "ghost: you (west) against the enemy's recorded path from round 1",
        "ghost: same as round 1",
        "phase: build\ntime: 12 min 34 s used of 60 min 00 s (47 min 26 s left)\nmoney: $1.25 used of $15.00 ($13.75 left)",
        "check: FAILED",
        "unknown opponent \"spinner\"",
        "unknown opponent \"seeker\"",
        "unknown opponent \"rush@dodgeRange=1\"",
        "### done",
    ] {
        assert!(text.contains(want), "the transcript lacks {want:?}:\n{text}");
    }
    for bot in battlebench::house::HOUSE {
        assert!(text.contains(&format!("battle: you (east) against {bot} on practice map 7")), "no battle against {bot}:\n{text}");
        let s = std::fs::read_to_string(ws.join(format!("practice/{bot}-map7-east/summary.json"))).unwrap();
        assert!(s.contains("\"pov\":\"east\"") && !s.contains("\"bots\""), "a house battle's record is the side's view only");
        assert!(!ws.join(format!("practice/{bot}-map7-east/scripts")).exists());
    }

    // Every TOOLS.md command is used by the stand-in.
    let tools = std::fs::read_to_string(repo().join("pack/TOOLS.md")).unwrap();
    let standin = std::fs::read_to_string(repo().join("tests/standin.sh")).unwrap();
    let mut cmds = 0;
    for l in tools.lines() {
        if let Some(c) = l.strip_prefix("## `").and_then(|r| r.strip_suffix('`')) {
            cmds += 1;
            let sub = c.strip_prefix("arena ").unwrap_or(c);
            let used = if c == "budget" { standin.contains("\"$BUDGET\"") } else { standin.contains(&format!("\"$ARENA\" {sub}")) };
            assert!(used, "the stand-in doesn't use {c}");
        }
    }
    assert_eq!(cmds, 8, "TOOLS.md has 8 commands");

    // No house bot code in any answer, any file the arena wrote, or the thin client.
    let lines = house_lines();
    assert!(leaks(&battlebench::house::source("rush").unwrap(), &lines).len() > 20, "the leak check sees house code");
    assert!(leaks(&text, &lines).is_empty(), "house code in an arena answer: {:?}", leaks(&text, &lines));
    let mut files = vec![];
    all_files(&ws, &mut files);
    assert!(files.len() > 60);
    for f in files {
        let body = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).to_string();
        assert!(leaks(&body, &lines).is_empty(), "house code in {}: {:?}", f.display(), leaks(&body, &lines));
    }
    let bin = String::from_utf8_lossy(&std::fs::read(&client).unwrap()).to_string();
    assert!(leaks(&bin, &lines).is_empty() && !bin.contains("function tick"), "the thin client carries JS");
}

/// Records every view a controller gets, as the JSON its script would see.
struct Rec {
    inner: Box<dyn Controller>,
    views: Arc<Mutex<Vec<String>>>,
}

impl Controller for Rec {
    fn name(&self) -> String {
        self.inner.name()
    }
    fn setup(&mut self, g: &Game) -> Reply {
        self.inner.setup(g)
    }
    fn tick(&mut self, v: &View) -> Reply {
        self.views.lock().unwrap().push(view_json(v));
        self.inner.tick(v)
    }
}

#[test]
fn arena_view_rebuilds_the_exact_view_every_tick() {
    // A script that throws every 7th tick, drives into walls and fires all the time, against bots that hit it.
    let rough = b"function tick(v) { if (v.tick % 7 == 3) throw new Error('x'); return {drive: 1, body: (v.tick * 7) % 360, turret: v.tick * 3, fire: true}; }";
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("arena-view");
    let _ = std::fs::remove_dir_all(&dir);
    for (map_seed, west, east) in [(3u64, "rough", "rush"), (8, "hunter", "rough"), (12, "example", "sniper")] {
        if let Some(bot) = [west, east].into_iter().find(|n| !["rough", "example"].contains(n) && !battlebench::house::HOUSE.contains(n)) {
            eprintln!("arena view on map {map_seed}: skipped, it needs the house bot {bot} (not in this copy of the code)");
            continue;
        }
        let views = [Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![]))];
        let mk = |n: &str| -> Box<dyn Controller> {
            match n {
                "rough" => Box::new(Script::new("js:rough", rough, Limits::BB1)),
                "example" => Box::new(Script::new("js:example", EXAMPLE.as_bytes(), Limits::BB1)),
                _ => controller(n).unwrap().0,
            }
        };
        let ctrls: [Box<dyn Controller>; 2] = [Box::new(Rec { inner: mk(west), views: views[0].clone() }), Box::new(Rec { inner: mk(east), views: views[1].clone() })];
        let rules = Rules::BB1;
        let rec = Battle::new(&rules, &generate(&rules, map_seed), ctrls, map_seed, 1, [0, 0]).run();
        let mut kinds = std::collections::BTreeSet::new();
        for (pov, who) in [(Pov::Neutral, ["west", "east"]), (Pov::Side(0), ["me", ""]), (Pov::Side(1), ["me", ""])] {
            let d = dir.join(format!("{map_seed}-{}", pov.name()));
            record::write(&d, &rec, pov).unwrap();
            let rp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("replay.json")).unwrap()).unwrap();
            let orders = std::fs::read_to_string(d.join("orders.csv")).unwrap();
            for (k, name) in who.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
                let slot = match pov {
                    Pov::Side(s) => s,
                    Pov::Neutral => k,
                };
                let got = views[slot].lock().unwrap();
                assert_eq!(got.len(), rec.result.as_ref().unwrap().ticks as usize);
                for (t, want) in got.iter().enumerate() {
                    let v = battlebench::view::view_at(&rp, &orders, name, t as u32).unwrap();
                    assert_eq!(&view_json(&v), want, "map {map_seed}, {} record, tank {name}, tick {t}", pov.name());
                    for h in &v.last {
                        kinds.insert(format!("{h:?}").split(['(', ' ', '{']).next().unwrap().to_string());
                    }
                }
            }
            // a side's record has no orders of the enemy, so its view can't be rebuilt there
            if let Pov::Side(_) = pov {
                assert!(battlebench::view::view_at(&rp, &orders, "enemy", 5).is_err());
            }
        }
        if map_seed == 3 {
            for k in ["Hit", "ShellHit", "ShellBurst", "StoppedByWall", "ScriptFailed"] {
                assert!(kinds.contains(k), "the rough battle exercises {k}: {kinds:?}");
            }
        }
    }
}
