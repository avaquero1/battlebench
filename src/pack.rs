//! The pack a model gets at the start (design 4.3) lives in `pack/`. This module makes the numbers table of
//! `pack/RULES.md` from `Rules::BB1` and `Limits::BB1`; tests/pack.rs fails when RULES.md doesn't carry it exactly.
//! It also cuts `pack/TOOLS.md`'s list of house bots to the bots in this copy of the code.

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
        ("Tick".into(), format!("1/20 s; a round is at most {} ticks ({} s)", thousands(r.max_ticks as u64), dec(r.max_ticks as i64, 20))),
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
    const WORDS: [&str; 7] = ["No", "One", "Two", "Three", "Four", "Five", "Six"];
    let mut out = String::new();
    let mut bots = false;
    for line in text.split_inclusive('\n') {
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
