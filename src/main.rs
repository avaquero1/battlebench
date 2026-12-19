//! The `battlebench` command: battles, maps, records, the arena, matches, series and the tools around them.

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
use battlebench::map::{check_with, generate_with, Recipe};
use battlebench::record::{self, Pov};
use battlebench::rules::Rules;
use battlebench::{bots, replay, sandbox, show};

const USAGE: &str = "\
battlebench (bb1): the engine core and the script sandbox

  battlebench battle --west BOT|FILE.js --east BOT|FILE.js [--seed N] [--map-seed N] [--round K] [--score W,E] [--rounds N]
                     [--battle B --battles N] [--out DIR] [--sides [--secret-map]]
      Plays one battle and writes its record to DIR (default out/battle-<seed>). --sides also writes each side's own
      view to DIR/west and DIR/east (--secret-map: with the map seed left out). The map comes from --map-seed (default:
      the battle's seed). --score is the match score before this round; --rounds N says it is a round of an N-round
      match (the side summaries then give the score after it and the next round's side). --battle B --battles N says
      it is battle B of a round of N battles (the round's own summary then gives the score).
  battlebench match --a LANE:MODEL[:EFFORT]|house:BOT --b ... [--deal bb1|smoke|test|FILE] [--maps S1,..,S5 | --set FILE]
                    [--seed N] [--id ID] [--out DIR] [--wait]
      Plays a whole match (design 4): the build, five rounds and four breaks, and writes the match folder (RUNNER.md).
      Exits 0 when the match ran to its end (result.json says rated, unrated or void), 1 when the run failed.
      SIGINT, SIGTERM or SIGHUP stops it: every lane
      is cut and waited for, the match is void with `stopped` in result.json, and the exit code is 128 + the signal
      (130 SIGINT, 143 SIGTERM, 129 SIGHUP).
  battlebench box SIDE_DIR [--ro-at SRC DEST]... [--env K=V]... -- CMD...
      Runs CMD in a side's model box (lanes call it).
  battlebench view MATCH_DIR... [--out DIR] [--open]
      Writes the replay page of each match folder (design 6): one self-contained HTML file, to the settings' \"views\"
      folder (default views/). --open opens it in the browser.
  battlebench sheet MATCH_DIR... [--out DIR]
      The stat sheet of each finished match: <id>-sheet.html (a fight card for a phone) and <id>-sheet.json, made of the
      match's records only (no model, no clock, no randomness: the same folder gives the same bytes).
  battlebench season [MATCH_DIR...] [--matches DIR] [--ratings FILE] [--title T] [--name FILE.html] [--out DIR]
      The season page: the matches, the table and the chart of rating against dollars per side.
  battlebench report [MATCH_DIR...] [--matches DIR] [--out DIR] [--name NAME] [--house FILE] [--gauntlet FILE|none]
      The season report from a folder of matches (design 5): ratings with bootstrap intervals, the gauntlet's Build
      and General, cost, flags; writes NAME-ratings.json (bb1-ratings/1), NAME.md and the season page NAME.html.
  battlebench ladder [MATCH_DIR...] [--series FILE.jsonl] [--house FILE] [--resamples N] [--out FILE]
      The Bradley-Terry ratings alone, from matches or from house-bot battles (series --jsonl).
  battlebench gauntlet SCRIPT.js|BOT... [--set FILE] [--threads 3] [--json]
      A script against the house bots of this copy on every gauntlet map, both sides: its share of battles won (design 5.7).
  battlebench replay DIR                 Plays a record again and checks every file is byte-identical: the record,
                                         both sides' views and the scripts (a round folder of several battles: each
                                         battle, and the round's summary.json and summary.md). A missing or extra
                                         file fails too. A match folder: every round, then that the rounds are the
                                         match's (seeds, maps, numbers, scripts, result.json's rounds and score).
  battlebench show DIR --tick T [--to T2] [--every N]
                                         The text picture of a record after tick T .
  battlebench map --seed N [--json]      A map from a seed, its checks and its picture .
  battlebench maps [--from N] [--count C] Generates and checks C maps; prints draws, cover and openness.
  battlebench mapset --seed-file FILE [--new] [--out DIR] [--sets K] [--gauntlet G] [--sums FILE | --check FILE]
                                         Match sets of 5 maps and G gauntlet maps from the secret seed in FILE (--new
                                         makes one, mode 600): writes set-k.json, gauntlet.json and every map.json to
                                         DIR (default: beside FILE, maps/), and prints their SHA256SUMS (--sums writes
                                         them; --check compares). The seed is never printed.
  battlebench series [--bots a,b,..] [--pairs ladder|all|self|a:b,..] [--maps N] [--from S] [--threads 3] [--jsonl FILE]
                    [--set FILE,..] [--seeds K]
                                         Many battles in one process, on maps S..S+N (or the maps of mapset files), both
                                         sides each, K battle seeds a map (default 1: the map's seed); prints the table.
                                         --rules k=v,.. and --recipe k=v,.. change the numbers (tuning; also for map/maps).
  battlebench bots                       The house bots (JS), the trick bots and the Rust test bots.
  battlebench calibrate [--tick-ops N] [--maps M]
                                         What the ops budget buys (a full-arena path search) and how fast battles run.
  battlebench numbers                    The numbers table of pack/RULES.md, made from Rules::BB1 and Limits::BB1.
  battlebench arena up --socket PATH [--budget FILE] [--threads 4]
                                         The practice arena service in its own bwrap (no network), on a Unix socket.
  battlebench arena serve --socket PATH [--budget FILE] [--threads 4] [--tick-rate 3600]
                                         The same service without the bwrap (`up` runs this inside it).
  battlebench arena COMMAND ...          The arena client (pack/TOOLS.md): check, battle, series, show, view, map, ghost,
                                         budget. Uses --socket or BB_ARENA_SOCKET; without either, runs in this process.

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

/// `battlebench arena ...`: the service (`serve`, `up`) or the client. The client talks to the socket of `--socket` or
/// BB_ARENA_SOCKET; without either it runs the same service in this process (handy for playing by hand).
fn arena(args: Vec<String>) -> Result<(), String> {
    use battlebench::arena::{Arena, BATTLES_AT_ONCE, TICKS_PER_SECOND};
    let cmd = args.first().cloned().unwrap_or_default();
    let rest = &args[1.min(args.len())..];
    let budget = arg(rest, "--budget").map(PathBuf::from);
    let threads = arg(rest, "--threads").map(|s| num(&s)).transpose()?.unwrap_or(BATTLES_AT_ONCE as u64) as usize;
    match cmd.as_str() {
        "serve" => {
            let socket = PathBuf::from(arg(rest, "--socket").ok_or("arena serve --socket PATH")?);
            let rate = arg(rest, "--tick-rate").map(|s| num(&s)).transpose()?.unwrap_or(TICKS_PER_SECOND as u64) as u32;
            std::sync::Arc::new(Arena::new(threads, rate, budget)).serve(&socket).map_err(|e| format!("arena serve: {e}"))
        }
        "up" => {
            let socket = PathBuf::from(arg(rest, "--socket").ok_or("arena up --socket PATH")?);
            let socket = std::path::absolute(&socket).map_err(|e| e.to_string())?;
            let budget = budget.map(|b| std::path::absolute(&b)).transpose().map_err(|e| e.to_string())?;
            Err(format!("arena up: bwrap didn't start: {}", battlebench::arena::up(&socket, budget.as_deref(), threads)))
        }
        _ => {
            let mut args = args;
            if args.is_empty() {
                args.push("help".into());
            }
            let code = if arg(&args, "--socket").is_some() || std::env::var_os("BB_ARENA_SOCKET").is_some() {
                let socket = battlebench::arena_client::socket_of(&args);
                battlebench::arena_client::main_with(args, &|req| battlebench::arena_client::call(&socket, req))
            } else {
                let a = Arena::new(threads.min(3), TICKS_PER_SECOND, budget);
                battlebench::arena_client::main_with(args, &|req| Ok(a.handle(req)))
            };
            if code == 0 {
                Ok(())
            } else {
                std::process::exit(code)
            }
        }
    }
}

/// `battlebench box SIDE [--ro-at SRC DEST]... [--env K=V]... -- CMD...`: runs CMD in the side's model box (a lane's
/// launch script calls it; src/boxes.rs says what the box sees).
fn model_box(args: &[String]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let side = PathBuf::from(args.first().ok_or("box SIDE_DIR [--ro-at SRC DEST]... [--env K=V]... -- CMD...")?);
    let b = battlebench::boxes::ModelBox::load(&side)?;
    let (mut extra, mut env, mut i) = (vec![], vec![], 1);
    while i < args.len() && args[i] != "--" {
        match args[i].as_str() {
            "--ro-at" if i + 2 < args.len() => {
                extra.push((PathBuf::from(&args[i + 1]), args[i + 2].clone()));
                i += 3;
            }
            "--env" if i + 1 < args.len() => {
                let (k, v) = args[i + 1].split_once('=').ok_or(format!("--env K=V, not {:?}", args[i + 1]))?;
                env.push((k.to_string(), v.to_string()));
                i += 2;
            }
            a => return Err(format!("box: unknown argument {a:?}")),
        }
    }
    let cmd: Vec<String> = args.get(i + 1..).map(|c| c.to_vec()).unwrap_or_default();
    let cmd = if cmd.is_empty() { vec!["/bin/bash".to_string(), "-l".to_string()] } else { cmd };
    let mut c = b.command(&extra, &env, &cmd).map_err(|e| e.to_string())?;
    Err(format!("box: {}", c.exec()))
}

fn run(args: Vec<String>) -> Result<(), String> {
    if args.first().map(String::as_str) == Some("arena") {
        return arena(args[1..].to_vec());
    }
    if args.first().map(String::as_str) == Some("match") {
        return battlebench::runner::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("box") {
        return model_box(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("view") {
        return battlebench::viewer::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("sheet") {
        return battlebench::sheet::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("season") {
        return battlebench::season::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("report") {
        return battlebench::report::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("ladder") {
        return battlebench::report::ladder_main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("gauntlet") {
        return battlebench::gauntlet::main(&args[1..]);
    }
    let cmd = args.first().cloned().unwrap_or_default();
    let rest = &args[1.min(args.len())..];
    let rules = match arg(rest, "--rules") {
        Some(spec) => Rules::BB1.with(&spec)?,
        None => Rules::BB1,
    };
    let recipe = match arg(rest, "--recipe") {
        Some(spec) => Recipe::BB1.with(&spec)?,
        None => Recipe::BB1,
    };
    match cmd.as_str() {
        "series" => {
            let bots: Vec<String> = arg(rest, "--bots").unwrap_or(battlebench::house::HOUSE.join(",")).split(',').map(String::from).collect();
            let pairs: Vec<(String, String)> = match arg(rest, "--pairs").as_deref().unwrap_or("ladder") {
                "ladder" => bots.windows(2).map(|w| (w[1].clone(), w[0].clone())).collect(),
                "all" => (0..bots.len()).flat_map(|i| (0..i).map(move |j| (i, j))).map(|(i, j)| (bots[i].clone(), bots[j].clone())).collect(),
                "self" => bots.iter().map(|b| (b.clone(), b.clone())).collect(),
                list => list.split(',').map(|p| p.split_once(':').map(|(a, b)| (a.to_string(), b.to_string())).ok_or(format!("pair {p:?}: a:b"))).collect::<Result<_, _>>()?,
            };
            let from = arg(rest, "--from").map(|s| num(&s)).transpose()?.unwrap_or(1000);
            let count = arg(rest, "--maps").map(|s| num(&s)).transpose()?.unwrap_or(50);
            let threads = arg(rest, "--threads").map(|s| num(&s)).transpose()?.unwrap_or(3) as usize;
            if threads > 3 {
                return Err("at most 3 battles at once".into());
            }
            let maps: Vec<u64> = match arg(rest, "--set") {
                // map sets (mapset): their seeds, in order
                Some(files) => {
                    let mut v = vec![];
                    for f in files.split(',') {
                        let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?).map_err(|e| format!("{f}: {e}"))?;
                        v.extend(j["maps"].as_array().ok_or(format!("{f}: no maps"))?.iter().filter_map(|x| x.as_u64()));
                    }
                    v
                }
                None => (from..from + count).collect(),
            };
            let seeds = arg(rest, "--seeds").map(|s| num(&s)).transpose()?.unwrap_or(1) as u32;
            let jsonl = arg(rest, "--jsonl").map(PathBuf::from);
            let sink = std::sync::Mutex::new(match &jsonl {
                Some(p) => Some(std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?),
                None => None,
            });
            let t0 = std::time::Instant::now();
            let done = std::sync::atomic::AtomicUsize::new(0);
            let total = pairs.len() * maps.len() * 2 * seeds.max(1) as usize;
            let games = battlebench::series::run_seeded(&rules, &recipe, &pairs, &maps, seeds, threads, &|g| {
                if let Some(f) = sink.lock().unwrap().as_mut() {
                    let _ = writeln!(f, "{}", g.json());
                }
                let n = done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                if n % 100 == 0 {
                    eprintln!("{n}/{total} battles, {:.0} s", t0.elapsed().as_secs_f64());
                }
            })?;
            if rules != Rules::BB1 {
                sayln!("rules: {}", rules.to_json());
            }
            if recipe != Recipe::BB1 {
                sayln!("recipe: {recipe:?}");
            }
            if arg(rest, "--set").is_some() {
                sayln!("{} maps of the sets, both sides each, {seeds} battle seed(s) a map; {:.0} s on {threads} threads", maps.len(), t0.elapsed().as_secs_f64());
            } else {
                sayln!("maps {from}..{} ({count}), both sides each; {:.0} s on {threads} threads", from + count - 1, t0.elapsed().as_secs_f64());
            }
            say!("{}", battlebench::series::report(&games));
            Ok(())
        }
        "battle" => {
            let west = arg(rest, "--west").ok_or("--west BOT is needed")?;
            let east = arg(rest, "--east").ok_or("--east BOT is needed")?;
            let seed = arg(rest, "--seed").map(|s| num(&s)).transpose()?.unwrap_or(1);
            let map_seed = arg(rest, "--map-seed").map(|s| num(&s)).transpose()?.unwrap_or(seed);
            let round = arg(rest, "--round").map(|s| num(&s)).transpose()?.unwrap_or(1) as u32;
            let score = match arg(rest, "--score") {
                Some(s) => {
                    let v: Vec<u32> = s.split(',').map(|x| x.parse().map_err(|_| format!("--score W,E: {s:?}"))).collect::<Result<_, _>>()?;
                    if v.len() != 2 {
                        return Err(format!("--score W,E: {s:?}"));
                    }
                    [v[0], v[1]]
                }
                None => [0, 0],
            };
            let out = PathBuf::from(arg(rest, "--out").unwrap_or(format!("out/battle-{seed}")));
            if recipe != Recipe::BB1 {
                return Err("--recipe is for series and map only (a record's map must be what its seed makes)".into());
            }
            let map = generate_with(&rules, &recipe, map_seed);
            let (w, wsrc) = sandbox::controller(&west)?;
            let (e, esrc) = sandbox::controller(&east)?;
            let t0 = std::time::Instant::now();
            let mut rec = Battle::new(&rules, &map, [w, e], seed, round, score).run();
            rec.meta.rounds = arg(rest, "--rounds").map(|s| num(&s)).transpose()?.unwrap_or(0) as u32;
            rec.meta.battles = arg(rest, "--battles").map(|s| num(&s)).transpose()?.unwrap_or(0) as u32;
            rec.meta.battle = arg(rest, "--battle").map(|s| num(&s)).transpose()?.unwrap_or(0) as u32;
            if rec.meta.battles > 1 && !(1..=rec.meta.battles).contains(&rec.meta.battle) {
                return Err(format!("--battle must be 1 to {} (--battles)", rec.meta.battles));
            }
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
                // --secret-map: a match round's map seed is secret (design 3.3), so the sides' views say null
                let mut side_rec = rec.clone();
                if rest.iter().any(|a| a == "--secret-map") {
                    side_rec.map.seed = None;
                }
                for slot in 0..2 {
                    let d = out.join(battlebench::engine::SIDES[slot]);
                    record::write(&d, &side_rec, Pov::Side(slot)).map_err(|e| e.to_string())?;
                }
            }
            say!("{}", record::summary_md(&rec, Pov::Neutral));
            let replay = std::fs::read(out.join("replay.json")).map_err(|e| e.to_string())?;
            sayln!("Record: {}  (replay.json sha256 {})  played in {secs:.2} s", out.display(), sha(&replay));
            Ok(())
        }
        "replay" => {
            let dir = PathBuf::from(rest.first().ok_or("replay DIR")?);
            // a match folder (every round, then the match's own facts), a round of several battles (each battle in turn,
            // then the round's files) or one battle
            let groups = replay::replay_any(&dir)?;
            let mut failed = vec![];
            for g in groups {
                let what = if g.what.is_empty() { String::new() } else { format!("{}: ", g.what) };
                for n in &g.notes {
                    sayln!("{what}note: {n}");
                }
                let bad: Vec<&String> = g.checks.iter().filter(|r| !r.1).map(|r| &r.0).collect();
                if !bad.is_empty() {
                    // said where it comes, so the lines stay in battle order, then the round's own
                    sayln!("{what}different: {}", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
                    failed.push(g.what.clone());
                    continue;
                }
                match g.kind {
                    replay::Kind::Round => sayln!("{what}identical: {} files ({})", g.checks.len(), g.checks.iter().map(|r| r.0.as_str()).collect::<Vec<_>>().join(", ")),
                    replay::Kind::Match => sayln!("{what}agrees: {} checks (seeds, maps, battle numbers, scores, scripts and result.json)", g.checks.len()),
                    replay::Kind::Battle => {
                        let rel = if g.rel.is_empty() { "replay.json".to_string() } else { format!("{}/replay.json", g.rel) };
                        let replay = battlebench::hostfile::read_host_bytes(&dir, rel, battlebench::hostfile::READ_MAX).unwrap_or_default();
                        sayln!("{what}identical: {} files (replay.json sha256 {})", g.checks.len(), sha(&replay));
                    }
                }
            }
            if failed.is_empty() {
                Ok(())
            } else if failed.iter().all(String::is_empty) {
                Err("not identical".to_string())
            } else {
                Err(format!("not identical: {}", failed.join(", ")))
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
            let map = generate_with(&rules, &recipe, seed);
            if rest.iter().any(|a| a == "--json") {
                sayln!("{}", record::map_json_of(&map, &rules.to_json()));
                return Ok(());
            }
            let st = check_with(&rules, &recipe, &map)?;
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
                let m = generate_with(&rules, &recipe, seed);
                if let Err(e) = check_with(&rules, &recipe, &m) {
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
        "mapset" => {
            let seed_file = PathBuf::from(arg(rest, "--seed-file").ok_or("mapset --seed-file FILE")?);
            if !seed_file.exists() {
                if !rest.iter().any(|a| a == "--new") {
                    return Err(format!("{}: no seed (--new makes one)", seed_file.display()));
                }
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::create_dir_all(seed_file.parent().unwrap_or(std::path::Path::new("."))).map_err(|e| e.to_string())?;
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&seed_file).map_err(|e| format!("{}: {e}", seed_file.display()))?;
                writeln!(f, "{}", battlebench::mapset::new_seed()?).map_err(|e| e.to_string())?;
                eprintln!("a new seed in {}", seed_file.display());
            }
            let master = num(std::fs::read_to_string(&seed_file).map_err(|e| format!("{}: {e}", seed_file.display()))?.trim())?;
            let out = arg(rest, "--out").map(PathBuf::from).unwrap_or(seed_file.parent().unwrap_or(std::path::Path::new(".")).join("maps"));
            let sets = arg(rest, "--sets").map(|s| num(&s)).transpose()?.unwrap_or(1) as u32;
            let gauntlet = arg(rest, "--gauntlet").map(|s| num(&s)).transpose()?.unwrap_or(20) as u32;
            let sums = battlebench::mapset::write(&out, &rules, &recipe, &battlebench::mapset::seeds(master, sets, gauntlet))?;
            if let Some(f) = arg(rest, "--check") {
                let want = std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?;
                if want != sums {
                    return Err(format!("the maps from this seed don't match {f}:\n{sums}"));
                }
                sayln!("{} files match {f}", sums.lines().count());
                return Ok(());
            }
            if let Some(f) = arg(rest, "--sums") {
                std::fs::write(&f, &sums).map_err(|e| format!("{f}: {e}"))?;
            }
            say!("{sums}");
            Ok(())
        }
        "calibrate" => {
            let tick_ops = arg(rest, "--tick-ops").map(|s| num(&s)).transpose()?.unwrap_or(sandbox::Limits::BB1.tick_ops);
            let maps = arg(rest, "--maps").map(|s| num(&s)).transpose()?.unwrap_or(5);
            say!("{}", battlebench::calibrate::run(tick_ops, maps));
            Ok(())
        }
        "numbers" => {
            say!("{}", battlebench::pack::numbers_table(&Rules::BB1, &sandbox::Limits::BB1));
            Ok(())
        }
        "bots" => {
            sayln!("house: {}\ntricks: {}\nrust: {}", battlebench::house::HOUSE.join(", "), battlebench::house::TRICKS.join(", "), bots::NAMES.join(", "));
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // not eprintln!, which panics (exit 101) when stderr is gone, as it is after a hang-up
            let _ = writeln!(std::io::stderr(), "{e}");
            // a stopped match has a code of its own (128 + the signal), not a failure's 1
            battlebench::runner::stopped_exit_code(&e).map_or(ExitCode::FAILURE, ExitCode::from)
        }
    }
}
