//! Reading records back (for `show` and `replay`). Decimals are read as text-exact thousandths and tenths.

use serde_json::Value;
use std::path::Path;

use crate::map::Map;
use crate::rules::Rules;

pub fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn f(v: &Value, what: &str) -> Result<f64, String> {
    v.as_f64().ok_or_else(|| format!("{what}: not a number"))
}

pub fn milli(v: &Value, what: &str) -> Result<i64, String> {
    Ok((f(v, what)? * 1000.0).round() as i64)
}

pub fn deci(v: &Value, what: &str) -> Result<i64, String> {
    Ok((f(v, what)? * 10.0).round() as i64)
}

pub fn int(v: &Value, what: &str) -> Result<i64, String> {
    v.as_i64().ok_or_else(|| format!("{what}: not a whole number"))
}

/// A whole number of the record that must fit `T` (a tick count, an armour value): no wrapping into a smaller type.
fn small<T: TryFrom<i64>>(v: &Value, what: &str) -> Result<T, String> {
    T::try_from(int(v, what)?).map_err(|_| format!("{what}: out of range"))
}

/// The biggest side of a board a record may say, in tiles (bb1's is 40 by 24).
const MAX_SIDE: i64 = 256;

pub fn rules(v: &Value) -> Result<Rules, String> {
    let g = |k: &str| v.get(k).ok_or_else(|| format!("rules.{k} missing"));
    let zf = g("zone_final")?.as_array().ok_or("rules.zone_final")?;
    if zf.len() != 4 {
        return Err("rules.zone_final needs 4 numbers".into());
    }
    let r = Rules {
        width: int(g("width")?, "width")?,
        height: int(g("height")?, "height")?,
        max_ticks: small(g("max_ticks")?, "max_ticks")?,
        tank_radius: milli(g("tank_radius")?, "tank_radius")?,
        armour: small(g("armour")?, "armour")?,
        speed_ahead: milli(g("speed_ahead")?, "speed_ahead")?,
        speed_reverse: milli(g("speed_reverse")?, "speed_reverse")?,
        accel: milli(g("accel")?, "accel")?,
        decel: milli(g("decel")?, "decel")?,
        hull_turn: i32::try_from(deci(g("hull_turn")?, "hull_turn")?).map_err(|_| "hull_turn: out of range")?,
        turret_turn: i32::try_from(deci(g("turret_turn")?, "turret_turn")?).map_err(|_| "turret_turn: out of range")?,
        reload: small(g("reload")?, "reload")?,
        shell_speed: milli(g("shell_speed")?, "shell_speed")?,
        shell_substeps: Rules::BB1.shell_substeps,
        shell_radius: milli(g("shell_radius")?, "shell_radius")?,
        muzzle: milli(g("muzzle")?, "muzzle")?,
        damage: small(g("damage")?, "damage")?,
        zone_start: small(g("zone_start")?, "zone_start")?,
        zone_end: small(g("zone_end")?, "zone_end")?,
        zone_final: [milli(&zf[0], "zone")?, milli(&zf[1], "zone")?, milli(&zf[2], "zone")?, milli(&zf[3], "zone")?],
        zone_damage: small(g("zone_damage")?, "zone_damage")?,
    };
    Ok(r)
}

/// A map and its rules from map.json (or the `map` object of replay.json). The record is not trusted: the board its
/// rules give must be the board its rows draw, and both starts must be two numbers on it.
pub fn map(v: &Value) -> Result<(Map, Rules), String> {
    let rows: Vec<String> = v
        .get("rows")
        .and_then(|r| r.as_array())
        .ok_or("map: rows missing")?
        .iter()
        .map(|r| r.as_str().map(String::from).ok_or("map: a row is not text"))
        .collect::<Result<_, _>>()?;
    let rules = rules(v.get("rules").ok_or("map: rules missing")?)?;
    if !(1..=MAX_SIDE).contains(&rules.width) || !(1..=MAX_SIDE).contains(&rules.height) {
        return Err(format!("map: rules.width and rules.height are 1 to {MAX_SIDE} tiles, not {} by {}", rules.width, rules.height));
    }
    let wide = rows.first().map_or(0, |r| r.chars().count());
    if rows.len() as i64 != rules.height || wide as i64 != rules.width {
        return Err(format!("map: its rows are {wide} by {} tiles, but its rules say {} by {}", rows.len(), rules.width, rules.height));
    }
    let st = v.get("starts").ok_or("map: starts missing")?;
    let pt = |k: &str| -> Result<(i64, i64), String> {
        let bad = || format!("map: starts.{k} is two numbers on the board [x, y]");
        let a = st.get(k).and_then(|a| a.as_array()).filter(|a| a.len() == 2).ok_or_else(bad)?;
        let p = (milli(&a[0], "start")?, milli(&a[1], "start")?);
        if (0..=rules.width * 1000).contains(&p.0) && (0..=rules.height * 1000).contains(&p.1) {
            Ok(p)
        } else {
            Err(bad())
        }
    };
    let mut m = Map::from_rows(&rows, [pt("west")?, pt("east")?])?;
    m.seed = v.get("seed").and_then(|s| s.as_u64());
    m.draw = v.get("draw").and_then(|s| s.as_u64()).unwrap_or(0) as u32;
    Ok((m, rules))
}

/// The same, for a record that is to be played again: its rules must be bb1's, to the number. The engine plays any
/// rules it is given, so a record that names others (a tick limit of 4 billion, a speed of 0) would otherwise be played
/// as it says, or compared as if it had been bb1.
pub fn map_bb1(v: &Value) -> Result<(Map, Rules), String> {
    let (m, r) = map(v)?;
    if r != Rules::BB1 {
        return Err("map: the rules are not bb1's (a record is played again only under bb1's rules)".into());
    }
    Ok((m, r))
}
