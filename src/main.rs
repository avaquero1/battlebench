//! The `battlebench` command. Step 1 of the build: battles between Rust test bots, maps, records and the text view.

use sha2::{Digest, Sha256};
use std::io::Write as _;

/// print! that stops quietly when the reader goes away (`| head`).
macro_rules! say {
    ($($t:tt)*) => {{ let _ = write!(std::io::stdout(), $($t)*); }};
}
macro_rules! sayln {
    ($($t:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($t)*); }};
}
use std::path::PathBuf;
use std::process::ExitCode;

use battlebench::engine::Battle;
use battlebench::map::{check, generate};
use battlebench::record::{self, Pov};
use battlebench::rules::Rules;
use battlebench::{bots, replay, sandbox, show};

const USAGE: &str = "\
battlebench (bb1): the engine core and the script sandbox

  battlebench battle --west BOT|FILE.js --east BOT|FILE.js [--seed N] [--map-seed N] [--round K] [--out DIR] [--sides]
      Plays one battle and writes its record to DIR (default out/battle-<seed>). --sides also writes each side's own
      view to DIR/west and DIR/east. The map comes from --map-seed (default: the battle's seed).
  battlebench replay DIR                 Plays a record again and checks every file is byte-identical.
  battlebench show DIR --tick T [--to T2] [--every N]
                                         The text picture of a record after tick T (also: battlebench arena show).
  battlebench map --seed N [--json]      A map from a seed, its checks and its picture (also: battlebench arena map).
  battlebench maps [--from N] [--count C] Generates and checks C maps; prints draws, cover and openness.
  battlebench bots                       The Rust test bots.
  battlebench calibrate [--tick-ops N] [--maps M]
                                         What the ops budget buys (a full-arena path search) and how fast battles run.

Seeds are whole numbers (decimal or 0x hex).";

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn num(s: &str) -> Result<u64, String> {
    let r = match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16),
        None => s.parse(),
    };
    r.map_err(|_| format!("not a seed: {s:?}"))
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn run(mut args: Vec<String>) -> Result<(), String> {
    if args.first().map(String::as_str) == Some("arena") {
        args.remove(0);
    }
    let cmd = args.first().cloned().unwrap_or_default();
    let rest = &args[1.min(args.len())..];
    let rules = Rules::BB1;
    match cmd.as_str() {
        "battle" => {
            let west = arg(rest, "--west").ok_or("--west BOT is needed")?;
            let east = arg(rest, "--east").ok_or("--east BOT is needed")?;
            let seed = arg(rest, "--seed").map(|s| num(&s)).transpose()?.unwrap_or(1);
            let map_seed = arg(rest, "--map-seed").map(|s| num(&s)).transpose()?.unwrap_or(seed);
            let round = arg(rest, "--round").map(|s| num(&s)).transpose()?.unwrap_or(1) as u32;
            let out = PathBuf::from(arg(rest, "--out").unwrap_or(format!("out/battle-{seed}")));
            let map = generate(&rules, map_seed);
            let (w, wsrc) = sandbox::controller(&west)?;
            let (e, esrc) = sandbox::controller(&east)?;
            let t0 = std::time::Instant::now();
            let rec = Battle::new(&rules, &map, [w, e], seed, round, [0, 0]).run();
            let secs = t0.elapsed().as_secs_f64();
            record::write(&out, &rec, Pov::Neutral).map_err(|e| e.to_string())?;
            // the scripts that played go beside the neutral record, so `replay` can play it again
            for (slot, src) in [wsrc, esrc].into_iter().enumerate() {
                if let Some(src) = src {
                    let d = out.join("scripts");
                    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                    std::fs::write(d.join(format!("{}.js", battlebench::engine::SIDES[slot])), src).map_err(|e| e.to_string())?;
                }
            }
            if rest.iter().any(|a| a == "--sides") {
                for slot in 0..2 {
                    let d = out.join(battlebench::engine::SIDES[slot]);
                    record::write(&d, &rec, Pov::Side(slot)).map_err(|e| e.to_string())?;
                }
            }
            say!("{}", record::summary_md(&rec, Pov::Neutral));
            let replay = std::fs::read(out.join("replay.json")).map_err(|e| e.to_string())?;
            sayln!("Record: {}  (replay.json sha256 {})  played in {secs:.2} s", out.display(), sha(&replay));
            Ok(())
        }
        "replay" => {
            let dir = PathBuf::from(rest.first().ok_or("replay DIR")?);
            let res = replay::replay(&dir)?;
            let bad: Vec<&String> = res.iter().filter(|r| !r.1).map(|r| &r.0).collect();
            let replay = std::fs::read(dir.join("replay.json")).unwrap_or_default();
            if bad.is_empty() {
                sayln!("identical: {} files (replay.json sha256 {})", res.len(), sha(&replay));
                Ok(())
            } else {
                Err(format!("different: {}", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")))
            }
        }
        "show" => {
            let dir = PathBuf::from(rest.first().ok_or("show DIR --tick T")?);
            let from = arg(rest, "--tick").map(|s| num(&s)).transpose()?.unwrap_or(0) as u32;
            let to = arg(rest, "--to").map(|s| num(&s)).transpose()?.map(|v| v as u32).unwrap_or(from);
            let every = arg(rest, "--every").map(|s| num(&s)).transpose()?.unwrap_or(1) as u32;
            say!("{}", show::show_record(&dir, from, to, every)?);
            Ok(())
        }
        "map" => {
            let seed = num(&arg(rest, "--seed").ok_or("--seed N is needed")?)?;
            let map = generate(&rules, seed);
            if rest.iter().any(|a| a == "--json") {
                sayln!("{}", record::map_json_of(&map, &rules.to_json()));
                return Ok(());
            }
            let st = check(&rules, &map)?;
            sayln!(
                "map seed {seed} (draw {}): walls {}.{}%, open sight {}.{}%, start path {} tiles, centre block {}",
                map.draw,
                st.cover_pct10 / 10,
                st.cover_pct10 % 10,
                st.open_pct10 / 10,
                st.open_pct10 % 10,
                st.path,
                if st.centre_block { "yes" } else { "no" }
            );
            say!("{}", show::show_map(&map));
            Ok(())
        }
        "maps" => {
            let from = arg(rest, "--from").map(|s| num(&s)).transpose()?.unwrap_or(1);
            let count = arg(rest, "--count").map(|s| num(&s)).transpose()?.unwrap_or(100);
            let (mut draws, mut worst, mut failed) = (0u64, 0u32, 0u64);
            for seed in from..from + count {
                let m = generate(&rules, seed);
                if let Err(e) = check(&rules, &m) {
                    sayln!("seed {seed}: {e}");
                    failed += 1;
                }
                draws += m.draw as u64 + 1;
                worst = worst.max(m.draw + 1);
            }
            sayln!("{count} maps from seed {from}: {failed} failed the checks; draws per map: mean {}, most {worst}", draws / count.max(1));
            if failed > 0 {
                return Err("some maps failed".into());
            }
            Ok(())
        }
        "calibrate" => {
            let tick_ops = arg(rest, "--tick-ops").map(|s| num(&s)).transpose()?.unwrap_or(sandbox::Limits::BB1.tick_ops);
            let maps = arg(rest, "--maps").map(|s| num(&s)).transpose()?.unwrap_or(5);
            say!("{}", battlebench::calibrate::run(tick_ops, maps));
            Ok(())
        }
        "bots" => {
            sayln!("{}", bots::NAMES.join("\n"));
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
