//! Makes the list of house and trick bots from the files that are there, so a copy of the code without some house
//! bots (the public one) still builds. The bots keep the ladder's order, weakest first; a missing one is left out.

use std::fmt::Write;
use std::path::Path;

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
    writeln!(out, "\nfn part(name: &str) -> Option<&'static str> {{\n    Some(match name {{\n{arms}        _ => return None,\n    }})\n}}").unwrap();
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("bots.rs");
    std::fs::write(dest, out).unwrap();
}
