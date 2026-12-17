//! Done-when: the map generator's checks pass on at least 1,000 seeds (a fuzz test), and the checks catch broken maps.
use battlebench::map::{check, generate, path_len, Map};
use battlebench::rng::Rng;
use battlebench::rules::Rules;

const R: Rules = Rules::BB1;

#[test]
fn every_map_of_1200_seeds_passes_the_checks() {
    let mut rng = Rng::new(0xbb1);
    // 1,000 small seeds and 200 random 64-bit ones (the real match sets use secret 64-bit seeds)
    let seeds: Vec<u64> = (0..1000u64).chain((0..200).map(|_| rng.next_u64())).collect();
    let mut cover = (i64::MAX, 0);
    let mut open = (i64::MAX, 0);
    let mut blocks = 0;
    for &seed in &seeds {
        let m = generate(&R, seed);
        let st = check(&R, &m).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert_eq!(m.rotated(), m, "seed {seed}");
        assert!(path_len(&m, m.start_tile(0), m.start_tile(1)) >= 30);
        // the rectangles in map.json cover exactly the walls
        let mut from_rects = Map { walls: vec![false; m.walls.len()], ..m.clone() };
        for [x, y, w, h] in m.rects() {
            for tx in x..x + w {
                for ty in y..y + h {
                    assert!(!from_rects.is_wall(tx, ty), "rects overlap");
                    from_rects.set_wall(tx, ty, true);
                }
            }
        }
        assert_eq!(from_rects.walls, m.walls);
        cover = (cover.0.min(st.cover_pct10), cover.1.max(st.cover_pct10));
        open = (open.0.min(st.open_pct10), open.1.max(st.open_pct10));
        blocks += st.centre_block as u32;
    }
    eprintln!("1200 maps: cover {cover:?}, openness {open:?} (tenths of a percent), centre block on {blocks}");
    assert!(blocks > 400 && blocks < 800, "the centre block comes 1 in 2");
}

#[test]
fn one_seed_one_map() {
    for seed in [0u64, 1, 31, u64::MAX] {
        assert_eq!(generate(&R, seed), generate(&R, seed));
    }
    assert_ne!(generate(&R, 1).walls, generate(&R, 2).walls);
}

#[test]
fn the_checks_catch_broken_maps() {
    let good = generate(&R, 31);
    check(&R, &good).unwrap();
    let broken = |f: &dyn Fn(&mut Map)| {
        let mut m = good.clone();
        f(&mut m);
        check(&R, &m).err().expect("should fail")
    };
    // one wall without its twin
    let free = (0..40).find(|&x| !good.is_wall(x, 0) && x != 39 - x).unwrap();
    assert!(broken(&|m| m.set_wall(free, 0, true)).contains("symmetric"));
    // a wall in the final square (with its twin)
    assert!(broken(&|m| {
        m.set_wall(17, 9, true);
        m.set_wall(22, 14, true)
    })
    .contains("final square"));
    // a wall next to a start
    let (sx, sy) = good.start_tile(0);
    assert!(broken(&|m| {
        m.set_wall(sx + 1, sy, true);
        let (rx, ry) = m.rot_tile(sx + 1, sy);
        m.set_wall(rx, ry, true)
    })
    .contains("clear"));
    // a sealed pocket: wall off a corner
    assert!(broken(&|m| {
        for (x, y) in [(1, 0), (1, 1), (0, 1)] {
            m.set_wall(x, y, true);
            let (rx, ry) = m.rot_tile(x, y);
            m.set_wall(rx, ry, true);
        }
        m.set_wall(0, 0, false);
        m.set_wall(39, 23, false);
    })
    .contains("reached"));
    // an empty arena: too little cover
    assert!(broken(&|m| m.walls.iter_mut().for_each(|w| *w = false)).contains("cover"));
}

#[test]
fn a_map_set_comes_from_its_seed_and_shows_only_hashes() {
    // Design 3.3: the match sets and the gauntlet come from one secret seed (battlebench mapset). The same seed gives
    // the same files; their SHA256SUMS name no seed; `match --set` reads a set's file.
    use battlebench::map::Recipe;
    use battlebench::mapset;
    let master = 0x5eed_0000_bb1u64;
    let ms = mapset::seeds(master, 2, 20);
    assert_eq!((ms.sets.len(), ms.sets[0].len(), ms.gauntlet.len()), (2, 5, 20));
    let mut all: Vec<u64> = ms.sets.concat();
    all.extend(&ms.gauntlet);
    let n = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), n, "no map twice");
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-mapset");
    let _ = std::fs::remove_dir_all(&dir);
    let a = mapset::write(&dir.join("a"), &R, &Recipe::BB1, &ms).unwrap();
    let b = mapset::write(&dir.join("b"), &R, &Recipe::BB1, &mapset::seeds(master, 2, 20)).unwrap();
    assert_eq!(a, b, "the same seed, the same maps");
    assert_eq!(a.lines().count(), 2 * 5 + 20 + 3);
    for s in all.iter().chain([&master]) {
        assert!(!a.contains(&s.to_string()) && !a.contains(&format!("{s:x}")), "a seed in the sums");
    }
    let set: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("a/set-2.json")).unwrap()).unwrap();
    assert_eq!(set["maps"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect::<Vec<_>>(), ms.sets[1]);
    let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("a/gauntlet/map-20.json")).unwrap()).unwrap();
    assert_eq!(m["seed"].as_u64(), Some(ms.gauntlet[19]));
    assert_ne!(mapset::seeds(master + 1, 1, 0).sets[0], ms.sets[0]);
}
