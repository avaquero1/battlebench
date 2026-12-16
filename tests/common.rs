#![allow(dead_code)]
use battlebench::engine::{Battle, Record};
use battlebench::map::Map;
use battlebench::rules::Rules;

pub fn battle(map: &Map, bots: [&str; 2], seeds: [u64; 2]) -> Record {
    let r = Rules::BB1;
    let mk = |n: &str| battlebench::bots::by_name(n).unwrap();
    Battle::with_seeds(&r, map, [mk(bots[0]), mk(bots[1])], 0, seeds, 1, [0, 0]).run()
}
