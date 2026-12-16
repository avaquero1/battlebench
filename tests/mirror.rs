//! Done-when: the mirror test. Swapping sides on the 180°-turned map gives the mirrored battle, tick by tick, on
//! generated maps and on lopsided random maps; and a frame-relative bot against itself on a fair map is an exact mirror
//! and a draw (design 2.2).
mod common;
use battlebench::engine::{Ev, Record, Tank};
use battlebench::map::{generate, scramble, Map};
use battlebench::rules::Rules;
use battlebench::trig::norm;
use common::battle;

const R: Rules = Rules::BB1;

fn rot_tank(t: &Tank) -> Tank {
    let (x, y) = R.rot(t.x, t.y);
    Tank { x, y, hull: norm(t.hull + 1800), turret: norm(t.turret + 1800), ..t.clone() }
}

/// An event as it looks after the 180° turn with the sides swapped, with shells named by (owner, tick fired).
fn mirror_ev(rec: &Record, ev: &Ev, turn: bool) -> String {
    let sw = |s: usize| if turn { 1 - s } else { s };
    let p = |x: i64, y: i64| if turn { R.rot(x, y) } else { (x, y) };
    let h = |v: i32| if turn { norm(v + 1800) } else { v };
    let shell = |id: u32| {
        let s = &rec.shells[id as usize];
        (sw(s.owner), s.fired)
    };
    match ev {
        Ev::Fired { tank, shell: id, x, y, heading } => format!("fired {} {:?} {:?} {}", sw(*tank), shell(*id), p(*x, *y), h(*heading)),
        Ev::Hit { tank, by, shell: id, x, y, heading, damage, armour } => {
            format!("hit {} {} {:?} {:?} {} {damage} {armour}", sw(*tank), sw(*by), shell(*id), p(*x, *y), h(*heading))
        }
        Ev::Burst { tank, shell: id, x, y } => format!("burst {} {:?} {:?}", sw(*tank), shell(*id), p(*x, *y)),
        Ev::Bump { tank, by } => format!("bump {} {by}", sw(*tank)),
        Ev::Sight { seen } => format!("sight {seen}"),
        Ev::Zone { tank, damage, armour } => format!("zone {} {damage} {armour}", sw(*tank)),
        Ev::Error { tank, outcome, message } => format!("error {} {outcome:?} {message}", sw(*tank)),
        Ev::Warning { tank, message } => format!("warning {} {message}", sw(*tank)),
        Ev::Destroyed { tank } => format!("destroyed {}", sw(*tank)),
        Ev::End { winner, how, armour, margin } => {
            let a = if turn { [armour[1], armour[0]] } else { *armour };
            format!("end {:?} {how} {a:?} {margin}", winner.map(sw))
        }
    }
}

fn events_by_tick(rec: &Record, turn: bool) -> Vec<(u32, Vec<String>)> {
    let mut out: Vec<(u32, Vec<String>)> = vec![];
    for e in &rec.events {
        let s = mirror_ev(rec, &e.ev, turn);
        match out.last_mut() {
            Some((t, v)) if *t == e.tick => v.push(s),
            _ => out.push((e.tick, vec![s])),
        }
    }
    for (_, v) in out.iter_mut() {
        v.sort();
    }
    out
}

/// a is the battle (A west, B east) on map; b is (B west, A east) on map turned 180°. b must be a turned a.
fn assert_mirrored(a: &Record, b: &Record, what: &str) {
    assert_eq!(a.ticks.len(), b.ticks.len(), "{what}: lengths differ");
    for (ra, rb) in a.ticks.iter().zip(b.ticks.iter()) {
        assert_eq!(rot_tank(&ra.tanks[0]), rb.tanks[1], "{what}: tick {} tank A", ra.tick);
        assert_eq!(rot_tank(&ra.tanks[1]), rb.tanks[0], "{what}: tick {} tank B", ra.tick);
        assert_eq!(ra.sees, rb.sees, "{what}: tick {} sight", ra.tick);
    }
    assert_eq!(events_by_tick(a, true), events_by_tick(b, false), "{what}: events");
    let (ra, rb) = (a.result.as_ref().unwrap(), b.result.as_ref().unwrap());
    assert_eq!(ra.winner.map(|w| 1 - w), rb.winner, "{what}: winner");
    assert_eq!([ra.armour[1], ra.armour[0]], rb.armour, "{what}: armour");
    assert_eq!((ra.how, ra.ticks, ra.margin), (rb.how, rb.ticks, rb.margin), "{what}");
}

fn swap_test(map: &Map, bots: [&str; 2], seeds: [u64; 2], what: &str) -> Record {
    let a = battle(map, bots, seeds);
    let b = battle(&map.rotated(), [bots[1], bots[0]], [seeds[1], seeds[0]]);
    assert_mirrored(&a, &b, what);
    a
}

const PAIRS: [[&str; 2]; 4] = [["seeker", "sentry"], ["sentry", "seeker"], ["chaos", "seeker"], ["seeker", "chaos"]];

#[test]
fn swapping_sides_on_the_turned_map_mirrors_the_battle() {
    let (mut decided, mut shots) = (0, 0);
    for seed in 1..=30u64 {
        let map = generate(&R, seed);
        assert_eq!(map.rotated(), map, "a generated map is its own 180° turn");
        for bots in PAIRS {
            let a = swap_test(&map, bots, [seed, seed + 1000], &format!("map {seed} {bots:?}"));
            decided += a.result.as_ref().unwrap().winner.is_some() as u32;
            shots += a.shells.len();
        }
    }
    // the test is only worth something if the battles have fights in them
    assert!(decided > 60 && shots > 2000, "decided {decided}, shots {shots}");
}

#[test]
fn the_engine_favours_no_slot_on_lopsided_maps() {
    // Maps with no symmetry at all: the turned map is a different map, so this checks every rule, not the map.
    for seed in 1..=40u64 {
        let map = scramble(&R, seed);
        assert_ne!(map.rotated(), map);
        for bots in PAIRS {
            swap_test(&map, bots, [seed * 3, seed * 5], &format!("scramble {seed} {bots:?}"));
        }
    }
}

#[test]
fn a_bot_against_itself_on_a_fair_map_is_an_exact_mirror_and_a_draw() {
    for seed in 1..=30u64 {
        let map = generate(&R, seed);
        for bot in ["seeker", "sentry", "chaos"] {
            let rec = battle(&map, [bot, bot], [seed, seed]);
            for row in &rec.ticks {
                assert_eq!(rot_tank(&row.tanks[0]), row.tanks[1], "map {seed} {bot} tick {}", row.tick);
            }
            let r = rec.result.unwrap();
            assert_eq!(r.winner, None, "map {seed} {bot}");
            assert_eq!(r.margin, 0);
        }
    }
}
