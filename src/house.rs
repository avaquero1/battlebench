//! The house bots, written in JS: `js/house/lib.js` (shared helpers), `js/house/lib-strong.js` (the helpers of the
//! stronger bots, where this copy of the code has it) and the bot's own file.
//! Also the trick bots the tests play against `hunter` (`js/tricks/`). They run in the sandbox like any script.

const LIB: &str = include_str!("../js/house/lib.js");

// HOUSE, TRICKS and `part` come from build.rs: the bots whose files are in this copy of the code.
include!(concat!(env!("OUT_DIR"), "/bots.rs"));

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
    Some(format!("{pre}{LIB}{LIB_STRONG}\n// ---- {name} ----\n{p}"))
}
