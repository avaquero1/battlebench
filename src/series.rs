//! `battlebench series`: many battles between bots in one process (the guest is compiled once), on many maps and from
//! both sides, for tuning (step 3) and the house-bot ladder. Records are not written; each battle is one line of
//! results. At most `threads` battles run at once.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::api::Outcome;
use crate::engine::{Battle, Ev};
use crate::map::{generate_with, Recipe};
use crate::rules::Rules;
use crate::sandbox::controller;

/// One battle's result, from the point of view of the pair (a, b): `a_west` says who started west.
#[derive(Clone, Debug)]
pub struct Game {
    pub a: String,
    pub b: String,
    pub map_seed: u64,
    /// The battle's seed (Math.random's seeds come from it): the map's seed, or one of several on the same map.
    pub seed: u64,
    pub a_west: bool,
    pub winner: i8, // 1 = a won, -1 = b won, 0 = draw
    pub how: &'static str,
    pub ticks: u32,
    pub armour: [i32; 2], // [a, b]
    pub shots: [u32; 2],
    pub hits: [u32; 2],
    pub ops: [u64; 2],    // mean ops per tick
    pub errors: [u32; 2], // ticks that weren't ok
    pub first_sight: Option<u32>,
}

impl Game {
    pub fn json(&self) -> String {
        format!(
            "{{\"a\":\"{}\",\"b\":\"{}\",\"map\":{},\"seed\":{},\"a_west\":{},\"winner\":{},\"how\":\"{}\",\"ticks\":{},\"armour\":[{},{}],\"shots\":[{},{}],\"hits\":[{},{}],\"ops\":[{},{}],\"errors\":[{},{}],\"first_sight\":{}}}",
            self.a, self.b, self.map_seed, self.seed, self.a_west, self.winner, self.how, self.ticks, self.armour[0], self.armour[1],
            self.shots[0], self.shots[1], self.hits[0], self.hits[1], self.ops[0], self.ops[1], self.errors[0], self.errors[1],
            self.first_sight.map(|t| t.to_string()).unwrap_or("null".into())
        )
    }
}

/// Plays a (west) against b (east) or the other way round on the map of `map_seed`, with the map's seed as the battle's.
pub fn play(rules: &Rules, recipe: &Recipe, a: &str, b: &str, map_seed: u64, a_west: bool) -> Result<Game, String> {
    play_seeded(rules, recipe, a, b, map_seed, map_seed, a_west)
}

/// The same with a battle seed of its own (the seeds of both tanks' Math.random).
pub fn play_seeded(rules: &Rules, recipe: &Recipe, a: &str, b: &str, map_seed: u64, seed: u64, a_west: bool) -> Result<Game, String> {
    let map = generate_with(rules, recipe, map_seed);
    let (ca, _) = controller(a)?;
    let (cb, _) = controller(b)?;
    let (ctrls, sa, sb) = if a_west { ([ca, cb], 0, 1) } else { ([cb, ca], 1, 0) };
    let rec = Battle::new(rules, &map, ctrls, seed, 1, [0, 0]).run();
    let res = rec.result.clone().expect("a finished battle");
    let mut shots = [0u32; 2];
    let mut hits = [0u32; 2];
    let mut first_sight = None;
    for e in &rec.events {
        match &e.ev {
            Ev::Fired { tank, .. } => shots[*tank] += 1,
            Ev::Hit { by, .. } => hits[*by] += 1,
            Ev::Sight { seen: true } if first_sight.is_none() => first_sight = Some(e.tick),
            _ => {}
        }
    }
    let mut ops = [0u64; 2];
    let mut errors = [0u32; 2];
    for o in &rec.orders {
        ops[o.tank] += o.ops;
        errors[o.tank] += (o.outcome != Outcome::Ok) as u32;
    }
    let n = (res.ticks as u64).max(1);
    let winner = match res.winner {
        None => 0,
        Some(s) if s == sa => 1,
        Some(_) => -1,
    };
    Ok(Game {
        a: a.into(),
        b: b.into(),
        map_seed,
        seed,
        a_west,
        winner,
        how: res.how,
        ticks: res.ticks,
        armour: [res.armour[sa], res.armour[sb]],
        shots: [shots[sa], shots[sb]],
        hits: [hits[sa], hits[sb]],
        ops: [ops[sa] / n, ops[sb] / n],
        errors: [errors[sa], errors[sb]],
        first_sight,
    })
}

/// Every pair on every map, from both sides; `threads` battles at a time. `progress` is called after each battle.
pub fn run(rules: &Rules, recipe: &Recipe, pairs: &[(String, String)], maps: &[u64], threads: usize, progress: &(dyn Fn(&Game) + Sync)) -> Result<Vec<Game>, String> {
    run_seeded(rules, recipe, pairs, maps, 1, threads, progress)
}

/// The same, `seeds` battles per map and side: with 1 the battle's seed is the map's (as `run`), with more it is
/// `derive(map, "battle-i")` for i in 1..=seeds (the same walls, other dice).
pub fn run_seeded(rules: &Rules, recipe: &Recipe, pairs: &[(String, String)], maps: &[u64], seeds: u32, threads: usize, progress: &(dyn Fn(&Game) + Sync)) -> Result<Vec<Game>, String> {
    let mut jobs = vec![];
    for (a, b) in pairs {
        for &m in maps {
            for i in 1..=seeds.max(1) {
                let seed = if seeds <= 1 { m } else { crate::rng::derive(m, &format!("battle-{i}")) };
                for a_west in [true, false] {
                    jobs.push((a.clone(), b.clone(), m, seed, a_west));
                }
            }
        }
    }
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, Result<Game, String>)>> = Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for _ in 0..threads.max(1) {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some((a, b, m, seed, w)) = jobs.get(i) else { break };
                let g = play_seeded(rules, recipe, a, b, *m, *seed, *w);
                if let Ok(g) = &g {
                    progress(g);
                }
                out.lock().unwrap().push((i, g));
            });
        }
    });
    let mut v = out.into_inner().unwrap();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

/// Win share of a over b: (wins + draws / 2) / battles.
pub fn share(gs: &[&Game]) -> f64 {
    let w = gs.iter().filter(|g| g.winner == 1).count() as f64;
    let d = gs.iter().filter(|g| g.winner == 0).count() as f64;
    (w + d / 2.0) / gs.len().max(1) as f64
}

fn pct(v: &mut [u32], p: f64) -> u32 {
    v.sort_unstable();
    if v.is_empty() {
        return 0;
    }
    v[((v.len() - 1) as f64 * p).round() as usize]
}

/// The table: per pair, a's wins, draws, losses, win share, the length of battles and how they ended.
pub fn report(games: &[Game]) -> String {
    let mut s = String::new();
    let mut pairs: Vec<(String, String)> = vec![];
    for g in games {
        if !pairs.iter().any(|p| p.0 == g.a && p.1 == g.b) {
            pairs.push((g.a.clone(), g.b.clone()));
        }
    }
    writeln!(s, "{:<17} {:>5} {:>4} {:>4} {:>4} {:>6} {:>6} {:>5} {:>5} {:>5} {:>6} {:>6} {:>6}  {}", "a vs b", "n", "win", "draw", "loss", "share", "west", "p10s", "med s", "p90s", "30-80s", "time", "acc a/b", "ops a/b (k)").unwrap();
    for (a, b) in &pairs {
        let gs: Vec<&Game> = games.iter().filter(|g| &g.a == a && &g.b == b).collect();
        let n = gs.len();
        let w = gs.iter().filter(|g| g.winner == 1).count();
        let d = gs.iter().filter(|g| g.winner == 0).count();
        let mut t: Vec<u32> = gs.iter().map(|g| g.ticks).collect();
        let in_band = t.iter().filter(|&&x| (600..=1600).contains(&x)).count();
        let time = gs.iter().filter(|g| g.how == "time").count();
        let west_wins = gs.iter().filter(|g| (g.winner == 1 && g.a_west) || (g.winner == -1 && !g.a_west)).count();
        let decided = gs.iter().filter(|g| g.winner != 0).count();
        let acc = |k: usize| {
            let sh: u32 = gs.iter().map(|g| g.shots[k]).sum();
            let h: u32 = gs.iter().map(|g| g.hits[k]).sum();
            if sh == 0 { 0.0 } else { h as f64 * 100.0 / sh as f64 }
        };
        let ops = |k: usize| gs.iter().map(|g| g.ops[k]).sum::<u64>() / n.max(1) as u64 / 1000;
        writeln!(
            s,
            "{:<17} {:>5} {:>4} {:>4} {:>4} {:>5.1}% {:>5.1}% {:>5.1} {:>5.1} {:>5.1} {:>5.1}% {:>5.1}% {:>3.0}/{:<3.0} {}/{}",
            format!("{a} v {b}"),
            n,
            w,
            d,
            n - w - d,
            share(&gs) * 100.0,
            if decided == 0 { 0.0 } else { west_wins as f64 * 100.0 / decided as f64 },
            pct(&mut t, 0.1) as f64 / 20.0,
            pct(&mut t, 0.5) as f64 / 20.0,
            pct(&mut t, 0.9) as f64 / 20.0,
            in_band as f64 * 100.0 / n.max(1) as f64,
            time as f64 * 100.0 / n.max(1) as f64,
            acc(0),
            acc(1),
            ops(0),
            ops(1)
        )
        .unwrap();
    }
    let n = games.len();
    let d = games.iter().filter(|g| g.winner == 0).count();
    let mut t: Vec<u32> = games.iter().map(|g| g.ticks).collect();
    let in_band = t.iter().filter(|&&x| (600..=1600).contains(&x)).count();
    writeln!(
        s,
        "all: {n} battles, draws {:.1}%, length p10 {:.1} s, median {:.1} s, p90 {:.1} s, mean {:.1} s, 30-80 s {:.1}%",
        d as f64 * 100.0 / n.max(1) as f64,
        pct(&mut t, 0.1) as f64 / 20.0,
        pct(&mut t, 0.5) as f64 / 20.0,
        pct(&mut t, 0.9) as f64 / 20.0,
        t.iter().map(|&x| x as f64).sum::<f64>() / n.max(1) as f64 / 20.0,
        in_band as f64 * 100.0 / n.max(1) as f64
    )
    .unwrap();
    s
}
