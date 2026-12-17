//! JS scripts in the sandbox: budgets, soft and hard stops, memory, stack, restarts, the clock, Math.random, orders.
use battlebench::api::*;
use battlebench::engine::{Battle, Record};
use battlebench::map::generate;
use battlebench::record::{files, write, Pov};
use battlebench::replay::replay;
use battlebench::rng::derive;
use battlebench::rules::Rules;
use battlebench::sandbox::{drive_of, heading_of, pos_of, seed53, Limits, Script};
use std::path::PathBuf;

fn game(seed: u64) -> Game {
    let r = Rules::BB1;
    let map = generate(&r, 3);
    Game { rules: r, map: map.clone(), side: "west", me_start: map.starts[0], enemy_start: map.starts[1], round: 1, score: [0, 0], seed }
}

fn view(t: u32) -> View {
    View { tick: t, me: MeView { x: 3500, y: 4500, hull: 0, speed: 0, turret: 0, armour: 100, reload: 0 }, enemy: None, shells: vec![], zone: [0, 0, 40000, 24000], ops: 0, last: vec![] }
}

fn script(src: &str) -> Script {
    Script::new("test", src.as_bytes(), Limits::BB1)
}

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A script that uses the whole API: setup, the view, Math.random, Date.now, console.log and marks.
const PLAYER: &str = r#"
let home, enemyStart, lastSeen = null, turn = 0;
function setup(game) {
  home = game.me; enemyStart = game.enemy;
  console.log("setup", game.side, game.width, game.height, game.walls.length, game.rules.reload);
}
function tick(view) {
  const me = view.me, e = view.enemy;
  if (e) lastSeen = { x: e.x, y: e.y };
  const goal = lastSeen || enemyStart;
  const dx = goal.x - me.x, dy = goal.y - me.y;
  const to = Math.atan2(dy, dx) * 180 / Math.PI;
  if (view.last.some(h => h.type === "bump")) turn = (turn + 90 + Math.random() * 90) % 360;
  if (view.tick % 200 === 0) console.log("t", view.tick, Date.now(), me.x, me.y);
  const body = turn ? to + turn : to;
  if (Math.random() < 0.01) turn = 0;
  return {
    drive: e && Math.hypot(dx, dy) < 6 ? -0.3 : 1,
    body,
    turret: to + (Math.random() - 0.5) * 4,
    fire: !!e && me.reload === 0,
    marks: [{ x: goal.x, y: goal.y, text: "goal" }],
  };
}
"#;

fn js_battle(seed: u64, js_west: bool) -> (Record, Vec<u8>) {
    let rules = Rules::BB1;
    let map = generate(&rules, seed * 11);
    let name = Script::hash_name(PLAYER.as_bytes());
    let js: Box<dyn Controller> = Box::new(Script::new(&name, PLAYER.as_bytes(), Limits::BB1));
    let bot = battlebench::bots::by_name("seeker").unwrap();
    let ctrls = if js_west { [js, bot] } else { [bot, js] };
    (Battle::new(&rules, &map, ctrls, seed, 1, [0, 0]).run(), PLAYER.as_bytes().to_vec())
}

#[test]
fn a_js_battle_replays_byte_identical() {
    for (seed, js_west) in [(21u64, true), (22, false)] {
        let (rec, src) = js_battle(seed, js_west);
        let side = if js_west { "west" } else { "east" };
        // the script really played: no errors, ops counted, its log written
        assert!(rec.orders.iter().filter(|o| o.tank == (!js_west) as usize).all(|o| o.outcome == Outcome::Ok && o.ops > 0));
        assert!(rec.logs.iter().any(|(_, _, l)| l.starts_with("setup ")));
        let dir = tmp(&format!("js-replay-{seed}"));
        write(&dir, &rec, Pov::Neutral).unwrap();
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts").join(format!("{side}.js")), &src).unwrap();
        let res = replay(&dir).unwrap();
        // the ten files of the record, and the script beside it (checked by its hash)
        assert_eq!(res.len(), 11);
        assert!(res.contains(&(format!("scripts/{side}.js"), true)), "{res:?}");
        for (name, same) in &res {
            assert!(same, "seed {seed}: {name} differs on replay");
        }
        let (again, _) = js_battle(seed, js_west);
        for pov in [Pov::Neutral, Pov::Side(0), Pov::Side(1)] {
            assert_eq!(files(&rec, pov), files(&again, pov));
        }
        // a changed script is refused, not silently played
        std::fs::write(dir.join("scripts").join(format!("{side}.js")), b"function tick(){}").unwrap();
        assert!(replay(&dir).is_err());
    }
}

#[test]
fn soft_stop_keeps_the_vm_and_cant_be_caught() {
    let mut s = script(
        "let n = 0, caught = false;
         function tick(v) {
           n++;
           if (v.tick % 2 === 0) { try { for (;;) {} } catch (e) { caught = true } finally { caught = true } }
           return { turret: n, drive: caught ? -1 : 1 };
         }",
    );
    assert_eq!(s.setup(&game(1)).outcome, Outcome::Ok);
    let lim = Limits::BB1;
    for t in 0..6u32 {
        let r = s.tick(&view(t));
        if t % 2 == 0 {
            assert_eq!(r.outcome, Outcome::OutOfOps, "tick {t}");
            assert!(r.ops >= lim.tick_ops && r.ops < lim.tick_ops * 3 / 2, "soft stop at {} ops", r.ops);
            assert!(r.error.unwrap().contains("out of ops"));
        } else {
            // the globals survived the stop, and neither catch nor finally ran
            assert_eq!(r.outcome, Outcome::Ok, "tick {t}");
            assert_eq!(r.orders.turret, Some((t as i32 + 1) * 10));
            assert_eq!(r.orders.drive, Some(1000));
        }
    }
}

#[test]
fn hard_stop_restarts_the_vm_and_runs_setup_again() {
    let mut s = script(
        "let n = 0;
         function setup(g) { n = 100 }
         function tick(v) { n++; if (v.tick === 3) 'x'.repeat(1 << 24); return { turret: n } }",
    );
    assert_eq!(s.setup(&game(1)).outcome, Outcome::Ok);
    let got: Vec<(Outcome, Option<i32>, u64)> = (0..6).map(|t| s.tick(&view(t))).map(|r| (r.outcome, r.orders.turret, r.ops)).collect();
    let hard = Limits::BB1.tick_ops * 3 / 2;
    assert_eq!(got[0..3].iter().map(|g| g.1).collect::<Vec<_>>(), [Some(1010), Some(1020), Some(1030)]);
    assert_eq!((got[3].0, got[3].2), (Outcome::Restart, hard), "a built-in that never polls runs into the hard stop");
    // tick 4: a new VM, setup again (n = 100), then the tick: the old globals are gone
    assert_eq!((got[4].0, got[4].1), (Outcome::Ok, Some(1010)));
    assert_eq!(got[5].1, Some(1020));
}

#[test]
fn memory_limit_is_an_error_inside_the_script() {
    let lim = Limits { tick_ops: 500_000_000, ..Limits::BB1 };
    let mut s = Script::new(
        "mem",
        b"let k = [];
          function tick(v) {
            if (v.tick === 0) { for (;;) k.push(new Float64Array(1 << 20)) }
            if (v.tick === 1) { try { k.push(new Float64Array(1 << 20)) } catch (e) { console.log('caught') } }
            if (v.tick === 2) k = [];
            return { drive: 0.5 };
          }",
        lim.clone(),
    );
    assert_eq!(s.setup(&game(1)).outcome, Outcome::Ok);
    let r0 = s.tick(&view(0));
    assert_eq!(r0.outcome, Outcome::Error);
    assert!(r0.error.as_deref().unwrap().contains("out of memory"), "{:?}", r0.error);
    // QuickJS-ng makes every InternalError (out of memory, string too long) uncatchable: the catch doesn't run, the
    // tick fails, and the VM and its globals stay (no restart)
    let r1 = s.tick(&view(1));
    assert_eq!(r1.outcome, Outcome::Error);
    assert!(r1.log.is_empty(), "the catch didn't run");
    // after the script frees its memory, the same VM goes on
    let r2 = s.tick(&view(2));
    assert_eq!((r2.outcome, r2.orders.drive), (Outcome::Ok, Some(500)));
}

#[test]
fn deep_recursion_is_a_range_error_not_a_crash() {
    let mut s = script(
        "let d = 0; function f(n) { d++; return [n].map(x => x ? f(x - 1) : 0)[0] }
         function tick() { d = 0; try { f(1e9) } catch (e) { console.log(e.name, d > 500) } return {} }",
    );
    s.setup(&game(1));
    let r = s.tick(&view(0));
    assert_eq!(r.outcome, Outcome::Ok);
    assert_eq!(r.log, vec!["RangeError true".to_string()]);
}

#[test]
fn a_script_is_dead_after_100_restarts() {
    let rules = Rules::BB1;
    let map = generate(&rules, 5);
    let src = b"let t = 0; function tick(v) { t = v.tick; 'x'.repeat(1 << 24); return {} }";
    let js: Box<dyn Controller> = Box::new(Script::new("js:loop", src, Limits::BB1));
    let rec = Battle::new(&rules, &map, [js, battlebench::bots::by_name("sentry").unwrap()], 5, 1, [0, 0]).run();
    let mine: Vec<_> = rec.orders.iter().filter(|o| o.tank == 0).collect();
    assert!(mine.len() > 120, "the round went on ({} ticks)", mine.len());
    assert!(mine[..100].iter().all(|o| o.outcome == Outcome::Restart));
    assert!(mine[100..].iter().all(|o| o.outcome == Outcome::Dead && o.ops == 0));
    let errs: Vec<_> = rec.events.iter().filter(|e| matches!(e.ev, battlebench::engine::Ev::Error { tank: 0, .. })).collect();
    assert_eq!(errs.len(), 100, "one error per restart, none for the dead ticks");
    let last = format!("{:?}", errs[99].ev);
    assert!(last.contains("dead script: 100 restarts"), "{last}");
    let summary = files(&rec, Pov::Neutral).into_iter().find(|f| f.0 == "orders.csv").unwrap().1;
    assert!(summary.contains(",dead\n"));
}

/// xoshiro256** seeded by splitmix64, as guest.c does it.
fn reference_random(seed: u64, n: usize) -> Vec<f64> {
    let mut x = seed;
    let mut sm = || {
        x = x.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    };
    let mut s = [sm(), sm(), sm(), sm()];
    (0..n)
        .map(|_| {
            let r = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
            let t = s[1] << 17;
            s[2] ^= s[0];
            s[3] ^= s[1];
            s[1] ^= s[2];
            s[0] ^= s[3];
            s[2] ^= t;
            s[3] = s[3].rotate_left(45);
            (r >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
        })
        .collect()
}

#[test]
fn math_random_is_seeded_by_game_seed() {
    let src = "function setup(g) { console.log(g.seed, Math.random(), Math.random(), Math.random()) } function tick() {}";
    let log = |seed: u64| script(src).setup(&game(seed)).log;
    let seed = derive(31, "west");
    let a = log(seed);
    assert_eq!(a, log(seed), "the same seed gives the same numbers");
    assert_ne!(a, log(derive(31, "east")), "the other side gets another stream");
    let r = reference_random(seed53(seed), 3);
    let want = format!("{} {} {} {}", seed53(seed), js_num(r[0]), js_num(r[1]), js_num(r[2]));
    assert_eq!(a, vec![want]);
}

/// How JS prints these numbers (shortest round-trip), for values in [0, 1).
fn js_num(f: f64) -> String {
    let s = format!("{f}");
    if s.contains('e') {
        panic!("tiny random value; pick another seed")
    }
    s
}

#[test]
fn the_clock_is_the_game_clock() {
    let mut s = script(
        "function setup() { console.log(Date.now(), performance.now()) }
         function tick(v) { console.log(v.tick, Date.now(), new Date().getTime(), performance.now(), new Date().toISOString()) }",
    );
    assert_eq!(s.setup(&game(1)).log, vec!["0 0".to_string()]);
    for t in [0u32, 1, 7, 1799] {
        let ms = t * 50;
        let iso = format!("1970-01-01T00:{:02}:{:02}.{:03}Z", ms / 60000, ms / 1000 % 60, ms % 1000);
        assert_eq!(s.tick(&view(t)).log, vec![format!("{t} {ms} {ms} {ms} {iso}")]);
    }
}

#[test]
fn bad_orders_become_warnings_and_good_ones_apply() {
    let mut s = script(
        r#"function tick(v) {
             if (v.tick === 1) return 5;
             if (v.tick === 2) return Promise.resolve({});
             return { drive: "fast", body: NaN, turret: -90, fire: 1, turrent: 3,
                      marks: [{ x: 1, y: 2, text: "ok" }, { x: "a", y: 1 }, 7, { x: 1.0625, y: -2.0625, text: 12 }, { x: 0, y: 0 }] };
           }"#,
    );
    s.setup(&game(1));
    let r = s.tick(&view(0));
    assert_eq!(r.outcome, Outcome::Ok);
    assert_eq!(r.orders.turret, Some(2700));
    assert_eq!((r.orders.drive, r.orders.body, r.orders.fire), (None, None, false));
    let m: Vec<(i64, i64, &str)> = r.orders.marks.iter().map(|m| (m.x, m.y, m.text.as_str())).collect();
    assert_eq!(m, [(1000, 2000, "ok"), (1063, -2063, "12")], "only the first 4 marks are read; bad ones dropped");
    let w = r.warnings.join("\n");
    for want in ["drive must be a number", "body must be a heading", "fire must be true or false", "marks[1]", "marks[2]", "unknown order \"turrent\""] {
        assert!(w.contains(want), "missing warning {want:?} in\n{w}");
    }
    assert!(s.tick(&view(1)).warnings[0].contains("returned a number"));
    assert!(s.tick(&view(2)).warnings[0].contains("Promise"));
}

#[test]
fn errors_keep_the_vm_and_report_the_stack() {
    let mut s = script("let n = 0; function tick(v) { n++; if (v.tick === 0) null.x; return { turret: n } }");
    s.setup(&game(1));
    let r = s.tick(&view(0));
    assert_eq!(r.outcome, Outcome::Error);
    let e = r.error.unwrap();
    assert!(e.contains("TypeError") && e.contains("tank.js:1"), "{e}");
    assert_eq!(s.tick(&view(1)).orders.turret, Some(20));
    // a script with no tick fails every tick, and a syntax error fails at load
    let mut s = script("function setup() {}");
    s.setup(&game(1));
    assert!(s.tick(&view(0)).error.unwrap().contains("tick is not a function"));
    let r = script("function tick( {").setup(&game(1));
    assert_eq!(r.outcome, Outcome::Error);
    assert!(r.error.unwrap().contains("SyntaxError"));
}

#[test]
fn floats_round_half_away_from_zero() {
    assert_eq!(drive_of(0.0005), Some(1));
    assert_eq!(drive_of(-0.0005), Some(-1));
    assert_eq!(drive_of(0.4994), Some(499));
    assert_eq!(drive_of(7.0), Some(1000));
    assert_eq!(drive_of(f64::NEG_INFINITY), Some(-1000));
    assert_eq!(drive_of(f64::NAN), None);
    assert_eq!(heading_of(0.05), Some(1));
    assert_eq!(heading_of(-0.05), Some(3599));
    assert_eq!(heading_of(-90.0), Some(2700));
    assert_eq!(heading_of(720.25), Some(3));
    assert_eq!(heading_of(1e300), Some(heading_of(1e300 % 360.0).unwrap()));
    assert_eq!(heading_of(f64::INFINITY), None);
    assert_eq!(pos_of(15.8905), Some(15891));
    assert_eq!(pos_of(-15.8905), Some(-15891));
    // a view position goes into JS as a decimal and comes back as the same integer
    for v in [0i64, 1, 15890, 39_999, 123_456] {
        let f: f64 = battlebench::fmt::milli(v).parse().unwrap();
        assert_eq!(pos_of(f), Some(v));
    }
}

#[test]
fn odd_scripts_never_break_the_engine() {
    // each line is a tick body; none may crash or hang the engine, and each gets an outcome
    let bodies = [
        "return { get drive() { throw new Error('getter') } }",
        "return { get drive() { for (;;) {} } }",
        "return new Proxy({}, { get() { return 1 }, ownKeys() { throw 1 } })",
        "return new Proxy({}, { get(t, k) { return k === 'marks' ? [1, 2] : 0.5 } })",
        "return { drive: 10n, body: Symbol('x'), turret: {}, fire: 'yes', marks: { length: 1e9 } }",
        "const a = []; a.length = 2 ** 32 - 1; return { marks: a }",
        "return { marks: [{ x: 1, y: 1, text: { toString() { throw new Error('t') } } }] }",
        "return { marks: [{ x: 1, y: 1, text: '\\u{1F600}'.repeat(500) + '\\ud800' }] }",
        "throw { toString() { for (;;) {} } }",
        "throw Symbol('s')",
        "throw null",
        "console.log('x'.repeat(100000)); return {}",
        "for (let i = 0; i < 2000; i++) console.log(i); return {}",
        "Promise.reject(new Error('later')); return {}",
        "(async () => { for (;;) await 0 })(); return {}",
        "Object.defineProperty(globalThis, 'tick', { get() { throw 1 } }); return {}",
        "globalThis.tick = 5; return {}",
        "JSON.parse = null; Object.prototype.drive = 1; return {}",
        "return Object.create(null)",
        "return [1, 2, 3]",
        "return function () {}",
        "eval('for(;;){}')",
        "new Function('return 1')(); return { drive: -Infinity, body: 1e308, turret: -1e-320 }",
    ];
    for (i, b) in bodies.iter().enumerate() {
        let src = format!("function tick(v) {{ {b} }}");
        let mut s = script(&src);
        s.setup(&game(1));
        for t in 0..3 {
            let r = s.tick(&view(t));
            if std::env::var("SHOW").is_ok() && t == 0 {
                eprintln!("{i:2} {:?} ops {} err {:?} warn {:?} orders {:?} log {} lines", r.outcome, r.ops, r.error.as_deref().map(|e| e.lines().next().unwrap_or("").chars().take(70).collect::<String>()), r.warnings, (r.orders.drive, r.orders.body, r.orders.turret, r.orders.marks.len()), r.log.len());
            }
            assert!(r.ops > 0 || r.outcome == Outcome::Ok || r.outcome == Outcome::Dead, "case {i} tick {t}: {r:?}");
            assert!(r.log.iter().map(|l| l.len() + 1).sum::<usize>() <= 64 * 1024, "case {i}: log over the cap");
        }
    }
}
