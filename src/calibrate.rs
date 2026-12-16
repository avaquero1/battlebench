//! `battlebench calibrate`: what the ops budget buys and how fast battles run (design 2.3, 2.5 and Appendix B).
//! The numbers go into sandbox.md. Ops are the same on every machine; the times are this machine's.

use std::fmt::Write as _;
use std::time::Instant;

use crate::api::Controller;
use crate::engine::{Battle, Record};
use crate::map::generate;
use crate::rules::Rules;
use crate::sandbox::{engine_and_module, Limits, Script};

const EXAMPLE: &str = include_str!("../js/example.js");
const PATHFINDER: &str = include_str!("../js/pathfinder.js");
const SPIN: &str = include_str!("../js/spin.js");
const CRASH: &str = include_str!("../js/crash.js");

fn js(src: &str, limits: &Limits) -> Box<dyn Controller> {
    Box::new(Script::new(&Script::hash_name(src.as_bytes()), src.as_bytes(), limits.clone()))
}

fn reps(n: u32) -> String {
    format!("globalThis.REPS = {n};\n{PATHFINDER}")
}

struct Run {
    rec: Record,
    secs: f64,
}

fn battle(a: Box<dyn Controller>, b: Box<dyn Controller>, seed: u64) -> Run {
    let rules = Rules::BB1;
    let map = generate(&rules, seed);
    let t0 = Instant::now();
    let rec = Battle::new(&rules, &map, [a, b], seed, 1, [0, 0]).run();
    Run { rec, secs: t0.elapsed().as_secs_f64() }
}

/// Ops per tick of one side: (median, largest, mean).
fn ops(rec: &Record, slot: usize) -> (u64, u64, u64) {
    let mut v: Vec<u64> = rec.orders.iter().filter(|o| o.tank == slot).map(|o| o.ops).collect();
    v.sort_unstable();
    let mean = v.iter().sum::<u64>() / v.len().max(1) as u64;
    (v[v.len() / 2], *v.last().unwrap_or(&0), mean)
}

fn m(x: u64) -> String {
    format!("{:.2} M", x as f64 / 1e6)
}

pub fn run(tick_ops: u64, seeds: u64) -> String {
    let mut s = String::new();
    let t0 = Instant::now();
    engine_and_module();
    writeln!(s, "Compiling the guest (once per process): {:.2} s", t0.elapsed().as_secs_f64()).unwrap();

    // What the budget buys: one full-arena path search, measured as the difference between 4 and 1 searches a tick,
    // with a budget so large nothing is stopped.
    let free = Limits { tick_ops: 100_000_000_000, ..Limits::BB1 };
    let mut per_search = vec![];
    let mut ns_per_op = vec![];
    for seed in 1..=seeds {
        let one = battle(js(&reps(1), &free), crate::bots::by_name("sentry").unwrap(), seed);
        let four = battle(js(&reps(4), &free), crate::bots::by_name("sentry").unwrap(), seed);
        let (o1, f1) = (ops(&one.rec, 0).2, ops(&four.rec, 0).2);
        per_search.push((f1.saturating_sub(o1)) / 3);
        let total_ops: u64 = four.rec.orders.iter().filter(|o| o.tank == 0).map(|o| o.ops).sum();
        ns_per_op.push(four.secs * 1e9 / total_ops.max(1) as f64);
    }
    per_search.sort_unstable();
    let search = per_search[per_search.len() / 2];
    ns_per_op.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let nsop = ns_per_op[ns_per_op.len() / 2];
    writeln!(s, "One full-arena path search (BFS, 8 neighbours, 40 x 24), median over {seeds} maps: {} ops (range {} - {})", m(search), m(per_search[0]), m(*per_search.last().unwrap())).unwrap();
    writeln!(s, "Time per op (JS work, 4 searches a tick): {:.3} ns, so 1 M ops = {:.3} ms on this PC", nsop, nsop * 1e6 / 1e6).unwrap();

    let lim = Limits { tick_ops, ..Limits::BB1 };
    writeln!(s, "\nBattles at a tick budget of {} ops (hard stop {}):", m(tick_ops), m(lim.tick_ops * lim.hard_num / lim.hard_den)).unwrap();
    writeln!(s, "| Battle | Ticks | Seconds | ms per tick | Ops per tick, median / max (west; east) |").unwrap();
    writeln!(s, "|---|---|---|---|---|").unwrap();
    let rows: Vec<(&str, Box<dyn Fn() -> (Box<dyn Controller>, Box<dyn Controller>)>)> = vec![
        ("seeker vs sentry (Rust bots, no JS)", Box::new(|| (crate::bots::by_name("seeker").unwrap(), crate::bots::by_name("sentry").unwrap()))),
        ("example.js vs seeker", Box::new(|| (js(EXAMPLE, &Limits { tick_ops, ..Limits::BB1 }), crate::bots::by_name("seeker").unwrap()))),
        ("pathfinder.js vs example.js", Box::new(|| (js(&reps(1), &Limits { tick_ops, ..Limits::BB1 }), js(EXAMPLE, &Limits { tick_ops, ..Limits::BB1 })))),
        ("pathfinder.js vs pathfinder.js", Box::new(|| (js(&reps(1), &Limits { tick_ops, ..Limits::BB1 }), js(&reps(1), &Limits { tick_ops, ..Limits::BB1 })))),
        ("spin.js vs spin.js (whole budget every tick)", Box::new(|| (js(SPIN, &Limits { tick_ops, ..Limits::BB1 }), js(SPIN, &Limits { tick_ops, ..Limits::BB1 })))),
        ("crash.js vs crash.js (hard stop, 100 restarts)", Box::new(|| (js(CRASH, &Limits { tick_ops, ..Limits::BB1 }), js(CRASH, &Limits { tick_ops, ..Limits::BB1 })))),
    ];
    for (name, mk) in rows {
        let (a, b) = mk();
        let r = battle(a, b, 7);
        let ticks = r.rec.ticks.len();
        let (w, e) = (ops(&r.rec, 0), ops(&r.rec, 1));
        let errs = r.rec.orders.iter().filter(|o| o.outcome != crate::api::Outcome::Ok).count();
        writeln!(
            s,
            "| {name} | {ticks} | {:.2} | {:.3} | {} / {}; {} / {} | {}",
            r.secs,
            r.secs * 1e3 / ticks as f64,
            m(w.0),
            m(w.1),
            m(e.0),
            m(e.1),
            if errs > 0 { format!("{errs} failed ticks") } else { String::new() }
        )
        .unwrap();
    }
    s
}
