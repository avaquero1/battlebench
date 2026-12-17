//! Map sets (design 3.3): match sets of five maps and the gauntlet's maps, all made from one secret 64-bit seed. The
//! seed stays private (a git-ignored folder); only the maps' SHA-256s are shared, so a set can be checked later without
//! being shown. Map j of set k is the map of `derive(seed, "set-k-map-j")`, gauntlet map g that of
//! `derive(seed, "gauntlet-g")`.

use std::fmt::Write as _;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::map::{check_with, generate_with, Recipe};
use crate::record::map_json_of;
use crate::rng::derive;
use crate::rules::Rules;

pub const MAPS_PER_SET: u32 = 5;

/// The map seeds of `sets` match sets and `gauntlet` gauntlet maps.
pub struct MapSet {
    pub sets: Vec<Vec<u64>>,
    pub gauntlet: Vec<u64>,
}

pub fn seeds(master: u64, sets: u32, gauntlet: u32) -> MapSet {
    MapSet {
        sets: (1..=sets).map(|k| (1..=MAPS_PER_SET).map(|j| derive(master, &format!("set-{k}-map-{j}"))).collect()).collect(),
        gauntlet: (1..=gauntlet).map(|g| derive(master, &format!("gauntlet-{g}"))).collect(),
    }
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Writes `DIR/set-k.json` and `DIR/gauntlet.json` (`{"format": "bb1-mapset/1", "name", "maps": [seeds]}`, which
/// `battlebench match --set` and `series --set` read) and each map's `map.json` (RECORD.md) as `DIR/set-k/map-j.json`
/// and `DIR/gauntlet/map-g.json`. Every map passes the checks of design 3.2. Returns SHA256SUMS lines for every file
/// written (paths relative to DIR, sorted).
pub fn write(dir: &Path, rules: &Rules, recipe: &Recipe, set: &MapSet) -> Result<String, String> {
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut group = |name: String, seeds: &[u64]| -> Result<(), String> {
        let list = seeds.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(",");
        files.push((format!("{name}.json"), format!("{{\"format\":\"bb1-mapset/1\",\"name\":\"{name}\",\"maps\":[{list}]}}\n").into_bytes()));
        for (i, &s) in seeds.iter().enumerate() {
            let m = generate_with(rules, recipe, s);
            check_with(rules, recipe, &m).map_err(|e| format!("{name} map {}: {e}", i + 1))?;
            files.push((format!("{name}/map-{}.json", i + 1), (map_json_of(&m, &rules.to_json()) + "\n").into_bytes()));
        }
        Ok(())
    };
    for (k, s) in set.sets.iter().enumerate() {
        group(format!("set-{}", k + 1), s)?;
    }
    if !set.gauntlet.is_empty() {
        group("gauntlet".into(), &set.gauntlet)?;
    }
    files.sort();
    let mut sums = String::new();
    for (rel, bytes) in &files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| format!("{}: {e}", p.display()))?;
        std::fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        writeln!(sums, "{}  {rel}", sha(bytes)).unwrap();
    }
    Ok(sums)
}

/// A new secret seed from the system's random source, as text (16 hex digits).
pub fn new_seed() -> Result<String, String> {
    use std::io::Read;
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| e.to_string())?;
    Ok(format!("0x{:016x}", u64::from_le_bytes(b)))
}
