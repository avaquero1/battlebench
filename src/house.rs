//! The house bots of design 4.6 (step 3), written in JS: `js/house/lib.js` (shared helpers) followed by the bot's own
//! file. Also the trick bots the tests play against `hunter` (`js/tricks/`). They run in the sandbox like any script.

const LIB: &str = include_str!("../js/house/lib.js");

/// The six house bots, weakest first (the ladder).
pub const HOUSE: [&str; 6] = ["still", "wander", "rush", "strafe", "sniper", "hunter"];
/// Trivial tricks that must not beat `hunter`.
pub const TRICKS: [&str; 4] = ["spinner", "circler", "camper", "centre"];

fn part(name: &str) -> Option<&'static str> {
    Some(match name {
        "still" => include_str!("../js/house/still.js"),
        "wander" => include_str!("../js/house/wander.js"),
        "rush" => include_str!("../js/house/rush.js"),
        "strafe" => include_str!("../js/house/strafe.js"),
        "sniper" => include_str!("../js/house/sniper.js"),
        "hunter" => include_str!("../js/house/hunter.js"),
        "spinner" => include_str!("../js/tricks/spinner.js"),
        "circler" => include_str!("../js/tricks/circler.js"),
        "camper" => include_str!("../js/tricks/camper.js"),
        "centre" => include_str!("../js/tricks/centre.js"),
        _ => return None,
    })
}

/// The whole script of a house or trick bot. For tuning, `name@k=v;k=v` sets `globalThis.TUNE = {k: v, ...}` first,
/// which the bot's `P` defaults give way to (values are JS numbers).
pub fn source(spec: &str) -> Option<String> {
    let (name, tune) = spec.split_once('@').unwrap_or((spec, ""));
    let p = part(name)?;
    let mut pre = String::new();
    if !tune.is_empty() {
        let kv: Vec<String> = tune.split(';').filter_map(|kv| kv.split_once('=')).map(|(k, v)| format!("{k}: {v}")).collect();
        pre = format!("globalThis.TUNE = {{{}}};\n", kv.join(", "));
    }
    Some(format!("{pre}{LIB}\n// ---- {name} ----\n{p}"))
}
