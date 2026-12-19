//! The pack a model gets at the start (design 4.3) lives in `pack/`. This module makes the numbers table of
//! `pack/RULES.md` from `Rules::BB1` and `Limits::BB1`; tests/pack.rs fails when RULES.md doesn't carry it exactly.
//! It also cuts `pack/TOOLS.md`'s list of house bots to the bots in this copy of the code, and its `tsc` line to a box
//! that has `tsc`, and says what a match's box and arena ran on.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::house::HOUSE;
use crate::rules::Rules;
use crate::sandbox::{Limits, JS_HEAP};

/// A whole number with commas: 1800 -> "1,800".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `v / den` as a short decimal: no trailing zeros, at most 3 places (60/1 -> "60", 15/10 -> "1.5").
fn dec(v: i64, den: i64) -> String {
    let whole = v / den;
    let mut frac = (v % den).abs() * 1000 / den;
    let mut places = 3;
    while places > 0 && frac % 10 == 0 {
        frac /= 10;
        places -= 1;
    }
    if places == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{frac:0places$}")
    }
}

/// Thousandths with at least two places: 100 -> "0.10", 450 -> "0.45", 5 -> "0.005".
fn tiles2(milli: i64) -> String {
    if milli % 10 == 0 {
        format!("{}.{:02}", milli / 1000, milli % 1000 / 10)
    } else {
        format!("{}.{:03}", milli / 1000, milli % 1000)
    }
}

/// The numbers table of RULES.md (design 1.12), one line per row.
pub fn numbers_table(r: &Rules, l: &Limits) -> String {
    let per_s = |milli_per_tick: i64| dec(milli_per_tick * 20, 1000);
    let [x1, y1, x2, y2] = r.zone_final;
    let rows = [
        ("Arena".to_string(), format!("{} × {} tiles; the edge is a wall", r.width, r.height)),
        ("Tick".into(), format!("1/20 s; a battle is at most {} ticks ({} s)", thousands(r.max_ticks as u64), dec(r.max_ticks as i64, 20))),
        ("Tank radius, armour".into(), format!("{} tiles; {}", tiles2(r.tank_radius), r.armour)),
        (
            "Top speed ahead, in reverse".into(),
            format!("{} and {} tiles per tick ({} and {} tiles per second)", tiles2(r.speed_ahead), tiles2(r.speed_reverse), per_s(r.speed_ahead), per_s(r.speed_reverse)),
        ),
        ("Speeding up, slowing down".into(), format!("{} and {} tiles per tick, each tick", tiles2(r.accel), tiles2(r.decel))),
        (
            "Hull turn, turret turn".into(),
            format!("{}° and {}° per tick ({}° and {}° per second)", dec(r.hull_turn as i64, 10), dec(r.turret_turn as i64, 10), dec(r.hull_turn as i64 * 2, 1), dec(r.turret_turn as i64 * 2, 1)),
        ),
        ("Reload".into(), format!("{} ticks ({} s)", r.reload, dec(r.reload as i64, 20))),
        (
            "Shell speed, radius, muzzle".into(),
            format!("{} tiles per tick ({} tiles per second); {}; {} tiles", tiles2(r.shell_speed), per_s(r.shell_speed), tiles2(r.shell_radius), tiles2(r.muzzle)),
        ),
        ("Damage".into(), format!("{} per hit", r.damage)),
        (
            "Zone".into(),
            format!(
                "shrinks from tick {} to tick {}, down to x {}–{}, y {}–{}; {} armour per tick outside",
                thousands(r.zone_start as u64),
                thousands(r.zone_end as u64),
                dec(x1, 1000),
                dec(x2, 1000),
                dec(y1, 1000),
                dec(y2, 1000),
                r.zone_damage
            ),
        ),
        (
            "Script limits".into(),
            format!(
                "{} million ops per tick, {} million in `setup`; {} MiB memory; `tank.js` at most {} KiB",
                thousands(l.tick_ops / 1_000_000),
                thousands(l.setup_ops / 1_000_000),
                JS_HEAP >> 20,
                l.source_bytes >> 10
            ),
        ),
    ];
    let mut s = String::from("| Thing | Value |\n|---|---|\n");
    for (k, v) in rows {
        s += &format!("| {k} | {v} |\n");
    }
    s
}

/// `pack/TOOLS.md` as a model gets it. The house bots' section lists only the bots in this copy of the code (`HOUSE`,
/// made by build.rs from the files there: a public copy may have fewer than six), and its count says how many.
/// With every bot there the text is unchanged.
pub fn tools_md(text: &str) -> String {
    tools_md_for(text, true)
}

/// `tools_md`, for a box that has `tsc` (the workbench image built with TypeScript, or a host /usr that has it) or has
/// not: without it TOOLS.md doesn't promise `tsc`.
pub fn tools_md_for(text: &str, tsc: bool) -> String {
    const WORDS: [&str; 7] = ["No", "One", "Two", "Three", "Four", "Five", "Six"];
    let mut out = String::new();
    let mut bots = false;
    for line in text.split_inclusive('\n') {
        if !tsc && line.starts_with("- `tsc`") {
            continue;
        }
        if line.starts_with("## ") {
            bots = line.trim_end() == "## The house bots";
        }
        if bots {
            if let Some(name) = line.strip_prefix("| `").and_then(|r| r.split('`').next()) {
                if !HOUSE.contains(&name) {
                    continue;
                }
            }
            if let Some(rest) = WORDS[1..].iter().find_map(|w| line.strip_prefix(w).and_then(|r| r.strip_prefix(" bots,"))) {
                let n = HOUSE.len();
                let count = WORDS.get(n).map(|w| w.to_string()).unwrap_or(n.to_string());
                out.push_str(&format!("{count} bot{},{rest}", if n == 1 { "" } else { "s" }));
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// Whether a model's box has the command: in the workbench image's `usr/bin` or `usr/local/bin`, or (no image) in the
/// host's `/usr`, which the box then uses.
pub fn box_has(image: Option<&Path>, cmd: &str) -> bool {
    let usr = image.map_or_else(|| Path::new("/usr").to_path_buf(), |w| w.join("usr"));
    ["bin", "local/bin"].iter().any(|d| std::fs::symlink_metadata(usr.join(d).join(cmd)).is_ok())
}

/// Whether a model's box can run the command: `box_has`, but the file must be there inside the box. A link is followed
/// the way the box sees it (an absolute target is under the image's root, or the host's `/`), and it must end at an
/// executable file under `usr/`. So `/usr/bin/node` linked into a user's home folder (a version manager's shim) is not
/// a node for the box: the box binds `/usr` and nothing of `/home`.
pub fn box_can_run(image: Option<&Path>, cmd: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let root = image.map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let usr = root.join("usr");
    let norm = |p: &Path| {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                c => out.push(c.as_os_str()),
            }
        }
        out
    };
    ["bin", "local/bin"].iter().any(|d| {
        let mut p = usr.join(d).join(cmd);
        for _ in 0..16 {
            let Ok(m) = std::fs::symlink_metadata(&p) else { return false };
            if !m.file_type().is_symlink() {
                return m.is_file() && m.permissions().mode() & 0o111 != 0;
            }
            let Ok(t) = std::fs::read_link(&p) else { return false };
            p = norm(&match t.strip_prefix("/") {
                Ok(rel) => root.join(rel),
                Err(_) => p.parent().unwrap_or(&root).join(&t),
            });
            if !p.starts_with(&usr) {
                return false;
            }
        }
        false
    })
}

/// What a match's boxes and arenas ran on, for `match.json`, `result.json` and the match page: the system of the model's
/// box (a workbench image, or the host's /usr), whether it has `tsc`, and how the arena's CPU and memory were capped.
/// A fallback (no image, or caps asked and not given) is in `words`, so a result shows it ran on one.
/// `image` is the workbench image's id (None: the host's /usr); `caps` is the runner's arena caps record.
pub fn environment(image: Option<&str>, tsc: bool, caps: &Value) -> Value {
    let how = caps["how"].as_str().unwrap_or("none");
    let asked = caps["asked"].as_str().unwrap_or(how);
    let system = match image {
        Some(id) => format!("workbench image {id}"),
        None => "host /usr (no workbench image)".to_string(),
    };
    let capped = if how == "systemd" {
        format!("arena caps systemd ({}% CPU, {} memory, {} threads)", caps["cpu_quota_pct"], caps["memory_max"].as_str().unwrap_or("?"), caps["threads"])
    } else if asked == "systemd" {
        "no arena caps (systemd was asked for and not available)".to_string()
    } else {
        "no arena caps (asked for none)".to_string()
    };
    json!({
        "system": if image.is_some() { "workbench image" } else { "host /usr" },
        "image": image,
        "tsc": tsc,
        "arena_caps": how,
        "words": format!("{system} · {} · {capped}", if tsc { "tsc" } else { "no tsc" }),
    })
}
