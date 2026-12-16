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

pub fn rules(v: &Value) -> Result<Rules, String> {
    let g = |k: &str| v.get(k).ok_or_else(|| format!("rules.{k} missing"));
    let zf = g("zone_final")?.as_array().ok_or("rules.zone_final")?;
    if zf.len() != 4 {
        return Err("rules.zone_final needs 4 numbers".into());
    }
    let r = Rules {
        width: int(g("width")?, "width")?,
        height: int(g("height")?, "height")?,
        max_ticks: int(g("max_ticks")?, "max_ticks")? as u32,
        tank_radius: milli(g("tank_radius")?, "tank_radius")?,
        armour: int(g("armour")?, "armour")? as i32,
        speed_ahead: milli(g("speed_ahead")?, "speed_ahead")?,
        speed_reverse: milli(g("speed_reverse")?, "speed_reverse")?,
        accel: milli(g("accel")?, "accel")?,
        decel: milli(g("decel")?, "decel")?,
        hull_turn: deci(g("hull_turn")?, "hull_turn")? as i32,
        turret_turn: deci(g("turret_turn")?, "turret_turn")? as i32,
        reload: int(g("reload")?, "reload")? as i32,
        shell_speed: milli(g("shell_speed")?, "shell_speed")?,
        shell_substeps: Rules::BB1.shell_substeps,
        shell_radius: milli(g("shell_radius")?, "shell_radius")?,
        muzzle: milli(g("muzzle")?, "muzzle")?,
        damage: int(g("damage")?, "damage")? as i32,
        zone_start: int(g("zone_start")?, "zone_start")? as u32,
        zone_end: int(g("zone_end")?, "zone_end")? as u32,
        zone_final: [milli(&zf[0], "zone")?, milli(&zf[1], "zone")?, milli(&zf[2], "zone")?, milli(&zf[3], "zone")?],
        zone_damage: int(g("zone_damage")?, "zone_damage")? as i32,
    };
    Ok(r)
}

/// A map and its rules from map.json (or the `map` object of replay.json).
pub fn map(v: &Value) -> Result<(Map, Rules), String> {
    let rows: Vec<String> = v
        .get("rows")
        .and_then(|r| r.as_array())
        .ok_or("map: rows missing")?
        .iter()
        .map(|r| r.as_str().map(String::from).ok_or("map: a row is not text"))
        .collect::<Result<_, _>>()?;
    let st = v.get("starts").ok_or("map: starts missing")?;
    let pt = |k: &str| -> Result<(i64, i64), String> {
        let a = st.get(k).and_then(|a| a.as_array()).ok_or(format!("map: starts.{k}"))?;
        Ok((milli(&a[0], "start")?, milli(&a[1], "start")?))
    };
    let mut m = Map::from_rows(&rows, [pt("west")?, pt("east")?])?;
    m.seed = v.get("seed").and_then(|s| s.as_u64());
    m.draw = v.get("draw").and_then(|s| s.as_u64()).unwrap_or(0) as u32;
    let rules = rules(v.get("rules").ok_or("map: rules missing")?)?;
    Ok((m, rules))
}
