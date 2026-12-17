#![allow(dead_code)]
use battlebench::engine::{Battle, Record};
use battlebench::map::Map;
use battlebench::rules::Rules;

pub fn battle(map: &Map, bots: [&str; 2], seeds: [u64; 2]) -> Record {
    let r = Rules::BB1;
    let mk = |n: &str| battlebench::bots::by_name(n).unwrap();
    Battle::with_seeds(&r, map, [mk(bots[0]), mk(bots[1])], 0, seeds, 1, [0, 0]).run()
}

/// True when every named house bot is in this copy of the code. The public copy may hold only some of them (see
/// release/public.txt), so a test that needs a missing one says which and is skipped.
pub fn have_bots(test: &str, bots: &[&str]) -> bool {
    let missing: Vec<&str> = bots.iter().copied().filter(|b| !battlebench::house::HOUSE.contains(b)).collect();
    if !missing.is_empty() {
        eprintln!("{test}: skipped, it needs the house bot(s) {} (not in this copy of the code)", missing.join(", "));
    }
    missing.is_empty()
}

/// The strongest house bot in this copy of the code (`hunter` when all six are there).
pub fn top_bot() -> &'static str {
    battlebench::house::HOUSE.last().unwrap()
}
