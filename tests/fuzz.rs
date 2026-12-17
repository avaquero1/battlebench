//! Fuzzing the engine: random orders (out of range, failing replies, floods of log and marks) on random maps never
//! crash it, and its invariants hold every tick.
mod common;
use battlebench::engine::Ev;
use battlebench::geom::{circle_hits_wall, dist2};
use battlebench::map::{generate, scramble};
use battlebench::rules::Rules;
use common::battle;

const R: Rules = Rules::BB1;

#[test]
fn random_orders_never_break_the_rules() {
    let mut battles = 0;
    for seed in 1..=150u64 {
        let maps = [scramble(&R, seed), generate(&R, seed + 5000)];
        for map in &maps {
            for bots in [["chaos", "chaos"], ["chaos", "seeker"], ["sentry", "chaos"]] {
                let rec = battle(map, bots, [seed, seed ^ 0xff]);
                battles += 1;
                assert!(rec.ticks.len() <= R.max_ticks as usize);
                assert!(rec.result.is_some());
                for row in &rec.ticks {
                    for t in &row.tanks {
                        assert!(!circle_hits_wall(map, t.x, t.y, R.tank_radius), "seed {seed}: tank in a wall at tick {}", row.tick);
                        assert!((0..=R.armour).contains(&t.armour));
                        assert!((-R.speed_reverse..=R.speed_ahead).contains(&t.speed));
                        assert!((0..3600).contains(&t.hull) && (0..3600).contains(&t.turret));
                        assert!((0..R.reload).contains(&t.reload));
                    }
                    let (a, b) = (&row.tanks[0], &row.tanks[1]);
                    assert!(dist2((a.x, a.y), (b.x, b.y)) >= (2 * R.tank_radius).pow(2), "seed {seed}: tanks overlap");
                }
                // a shell's path is the exact line from its muzzle; nothing flies after the round
                for s in &rec.shells {
                    if let Some(end) = s.ended {
                        assert!(end >= s.fired);
                        assert_eq!(s.at(s.flown), (s.end_x, s.end_y));
                    }
                }
                let logged: usize = rec.logs.iter().filter(|l| l.1 == 0).map(|l| l.2.len() + 1).sum();
                assert!(logged <= 64 * 1024);
                for t in 0..rec.ticks.len() as u32 {
                    assert!(rec.marks.iter().filter(|m| m.0 == t && m.1 == 0).count() <= 4);
                }
            }
        }
    }
    assert_eq!(battles, 900);
}

/// A hit and a zone tick are recorded at their full damage, with the armour after them (never below 0). Damage can meet
/// no armour: a shell on a tank with 3 left, then the zone in the same tick. So armour lost is the sum of each event's
/// armour before minus after, not of its damage; the stat sheet's numbers and tests/sheet.rs count it this way. Seed 155
/// is pinned because it has both.
#[test]
fn damage_past_zero_is_recorded_but_takes_no_armour() {
    let rec = battlebench::engine::play(&R, &generate(&R, 155 * 13 + 5), ["seeker", "chaos"], 155, 1).unwrap();
    let (mut armour, mut damage, mut past) = (R.armour, 0, vec![]);
    for e in &rec.events {
        let (kind, d, after) = match e.ev {
            Ev::Hit { tank: 1, damage, armour, .. } => ("hit", damage, armour),
            Ev::Zone { tank: 1, damage, armour } => ("zone", damage, armour),
            _ => continue,
        };
        assert!(after >= 0 && after <= armour, "{kind} at tick {}", e.tick);
        if d != armour - after {
            past.push((kind, e.tick, armour, after));
        }
        damage += d;
        armour = after;
    }
    assert_eq!(past, [("hit", 1045, 3, 0), ("zone", 1045, 0, 0)]);
    assert_eq!((damage, armour, rec.ticks.last().unwrap().tanks[1].armour), (R.armour + 8, 0, 0));
    assert_eq!(rec.result.as_ref().map(|r| (r.winner, r.how)), Some((Some(0), "destroyed")));
}
