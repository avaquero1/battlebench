//! Makes the list of house and trick bots from the files that are there, so a copy of the code without some house
//! bots (the public one) still builds. The bots keep the ladder's order, weakest first; a missing one is left out.
//! It also hashes the sources that decide a battle, so a record or a kept result can say which engine made it.

use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::path::Path;

/// The sources a battle's outcome depends on: the rules and the map, the simulation, the numbers it uses and the
/// host side of the script runtime. The guest itself has its own hash (sandbox.md).
const ENGINE: [&str; 11] = [
    "src/api.rs", "src/engine.rs", "src/geom.rs", "src/map.rs", "src/rng.rs", "src/rules.rs", "src/sandbox.rs", "src/sin_table.rs",
    "src/trig.rs", "src/bots.rs", "js/house/lib.js",
];

/// The helpers only the stronger house bots use. The public copy of the code leaves this file out.
const STRONG: &str = "js/house/lib-strong.js";

const LADDER: [&str; 6] = ["still", "wander", "rush", "strafe", "sniper", "hunter"];
const TRICKS: [&str; 4] = ["spinner", "circler", "camper", "centre"];

fn main() {
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let root = Path::new(&root);
    println!("cargo:rerun-if-changed=js/house");
    println!("cargo:rerun-if-changed=js/tricks");
    let mut out = String::new();
    let mut arms = String::new();
    for (dir, names, konst, doc) in [
        ("js/house", &LADDER[..], "HOUSE", "The house bots in this copy of the code, weakest first (the ladder)."),
        ("js/tricks", &TRICKS[..], "TRICKS", "Trivial tricks that must not beat `hunter`."),
    ] {
        let here: Vec<&str> = names.iter().copied().filter(|n| root.join(dir).join(format!("{n}.js")).is_file()).collect();
        let list: Vec<String> = here.iter().map(|n| format!("{n:?}")).collect();
        writeln!(out, "/// {doc}\npub const {konst}: [&str; {}] = [{}];", here.len(), list.join(", ")).unwrap();
        for n in here {
            let path = root.join(dir).join(format!("{n}.js"));
            println!("cargo:rerun-if-changed={}", path.display());
            writeln!(arms, "        {n:?} => include_str!({:?}),", path.display().to_string()).unwrap();
        }
    }
    let strong = root.join(STRONG);
    let strong = if strong.is_file() { format!("include_str!({:?})", strong.display().to_string()) } else { "\"\"".to_string() };
    writeln!(out, "\n/// `lib-strong.js`, or nothing where that file is not part of this copy of the code.\nconst LIB_STRONG: &str = {strong};").unwrap();
    writeln!(out, "\nfn part(name: &str) -> Option<&'static str> {{\n    Some(match name {{\n{arms}        _ => return None,\n    }})\n}}").unwrap();
    let mut h = Sha256::new();
    for f in ENGINE {
        println!("cargo:rerun-if-changed={f}");
        h.update(f.as_bytes());
        h.update(std::fs::read(root.join(f)).unwrap_or_default());
        // the shared helpers are `lib.js` followed by `lib-strong.js` where that file is present
        if f == "js/house/lib.js" {
            h.update(std::fs::read(root.join(STRONG)).unwrap_or_default());
        }
    }
    let engine: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=BB_ENGINE_SHA256={engine}");
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("bots.rs");
    std::fs::write(dest, out).unwrap();
}
