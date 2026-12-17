//! The licence check: every package in Cargo.lock has a licence the allowed list (release/allowed-licences.txt) can
//! meet, THIRD-PARTY-NOTICES.md names every one of them, and LICENSE and LICENSE-docs hold the official texts
//! (release/licence-texts.txt). It reads `cargo metadata`, offline.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Command;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn allowed_list() -> Vec<String> {
    let text = std::fs::read_to_string(repo().join("release/allowed-licences.txt")).unwrap();
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

/// The ways to meet an SPDX expression: each is a list of licences that must all be met. `/` is the old OR.
fn options(expr: &str) -> Vec<Vec<String>> {
    let spaced = expr.replace('/', " OR ").replace('(', " ( ").replace(')', " ) ");
    let toks: Vec<&str> = spaced.split_whitespace().collect();
    let mut pos = 0;
    fn alt(t: &[&str], pos: &mut usize) -> Vec<Vec<String>> {
        let mut r = conj(t, pos);
        while t.get(*pos) == Some(&"OR") {
            *pos += 1;
            r.extend(conj(t, pos));
        }
        r
    }
    fn conj(t: &[&str], pos: &mut usize) -> Vec<Vec<String>> {
        let mut r = atom(t, pos);
        while t.get(*pos) == Some(&"AND") {
            *pos += 1;
            let next = atom(t, pos);
            r = r.iter().flat_map(|a| next.iter().map(move |b| [a.clone(), b.clone()].concat())).collect();
        }
        r
    }
    fn atom(t: &[&str], pos: &mut usize) -> Vec<Vec<String>> {
        match t.get(*pos) {
            None | Some(&")") | Some(&"AND") | Some(&"OR") | Some(&"WITH") => vec![vec!["?malformed".into()]],
            Some(&"(") => {
                *pos += 1;
                let r = alt(t, pos);
                if t.get(*pos) == Some(&")") {
                    *pos += 1;
                    r
                } else {
                    vec![vec!["?malformed".into()]]
                }
            }
            Some(id) => {
                *pos += 1;
                let mut id = id.to_string();
                if t.get(*pos) == Some(&"WITH") {
                    id = format!("{id} WITH {}", t.get(*pos + 1).unwrap_or(&"?"));
                    *pos += 2;
                }
                vec![vec![id]]
            }
        }
    }
    let r = alt(&toks, &mut pos);
    if pos != toks.len() || r.iter().flatten().any(|l| l.starts_with('?')) {
        return vec![vec!["?malformed".into()]];
    }
    r
}

/// Whether a licence expression can be met with the allowed licences alone. No licence is not allowed.
fn allowed(expr: Option<&str>, list: &[String]) -> bool {
    match expr {
        None => false,
        Some(e) if e.trim().is_empty() => false,
        Some(e) => options(e).iter().any(|opt| opt.iter().all(|l| list.contains(l))),
    }
}

/// The packages of a `cargo metadata` document that fail the check, as "name version: licence".
fn refused(meta: &Value, list: &[String]) -> Vec<String> {
    let root = meta["resolve"]["root"].as_str().unwrap_or("");
    let mut bad = vec![];
    for p in meta["packages"].as_array().unwrap() {
        let lic = p["license"].as_str();
        let ok = if p["id"] == root { lic == Some("PolyForm-Noncommercial-1.0.0") } else { allowed(lic, list) };
        if !ok {
            bad.push(format!("{} {}: {}", p["name"].as_str().unwrap(), p["version"].as_str().unwrap(), lic.unwrap_or("no licence")));
        }
    }
    bad
}

fn metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or("cargo".into());
    let o = Command::new(cargo).args(["metadata", "--format-version", "1", "--locked", "--offline"]).current_dir(repo()).output().unwrap();
    assert!(o.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn the_check_refuses_a_licence_outside_the_list() {
    let list = allowed_list();
    for ok in ["MIT", "MIT OR Apache-2.0", "Apache-2.0 WITH LLVM-exception", "MIT/Apache-2.0", "(MIT OR Apache-2.0) AND Unicode-3.0", "MIT OR GPL-3.0-only", "Unlicense OR MIT"] {
        assert!(allowed(Some(ok), &list), "{ok} should pass");
    }
    for bad in ["GPL-3.0-only", "MIT AND GPL-2.0-or-later", "LGPL-2.1 OR MPL-2.0", "Apache-2.0 WITH Classpath-exception-2.0", "AGPL-3.0", "", "MIT OR", "(MIT", "SSPL-1.0"] {
        assert!(!allowed(Some(bad), &list), "{bad:?} should fail");
    }
    assert!(!allowed(None, &list), "a package with no licence fails");
    // a whole metadata document with one GPL package and one without a licence: both are named
    let mut meta = metadata();
    let pkgs = meta["packages"].as_array_mut().unwrap();
    let mut gpl = pkgs.iter().find(|p| p["name"] == "serde_json").unwrap().clone();
    gpl["name"] = "planted-gpl".into();
    gpl["license"] = "GPL-3.0-only".into();
    let mut none = gpl.clone();
    none["name"] = "planted-none".into();
    none["license"] = Value::Null;
    pkgs.push(gpl);
    pkgs.push(none);
    let bad = refused(&meta, &list);
    assert_eq!(bad.len(), 2, "{bad:?}");
    assert!(bad[0].starts_with("planted-gpl") && bad[0].ends_with("GPL-3.0-only"), "{bad:?}");
    assert!(bad[1].starts_with("planted-none") && bad[1].ends_with("no licence"), "{bad:?}");
    // and Battle Bench itself under any other licence fails
    let mut meta = metadata();
    let root = meta["resolve"]["root"].clone();
    for p in meta["packages"].as_array_mut().unwrap() {
        if p["id"] == root {
            p["license"] = "MIT".into();
        }
    }
    assert_eq!(refused(&meta, &list).len(), 1);
}

#[test]
fn every_dependency_has_an_allowed_licence() {
    let meta = metadata();
    let n = meta["packages"].as_array().unwrap().len();
    let bad = refused(&meta, &allowed_list());
    assert!(bad.is_empty(), "licences outside release/allowed-licences.txt:\n{}", bad.join("\n"));
    println!("licence check: {n} packages, all allowed");
}

#[test]
fn the_notices_name_every_crate() {
    let meta = metadata();
    let notices = std::fs::read_to_string(repo().join("THIRD-PARTY-NOTICES.md")).unwrap();
    let root = meta["resolve"]["root"].as_str().unwrap();
    for p in meta["packages"].as_array().unwrap().iter().filter(|p| p["id"] != root) {
        let row = format!("| {} | {} | {} |", p["name"].as_str().unwrap(), p["version"].as_str().unwrap(), p["license"].as_str().unwrap());
        assert!(notices.contains(&row), "THIRD-PARTY-NOTICES.md has no row {row} (run python3 -I release/notices.py)");
    }
    for part in ["QuickJS-ng", "Unicode License V3", "musl", "cloudlibc", "dlmalloc", "Geist", "Node.js", "TypeScript"] {
        assert!(notices.contains(part), "THIRD-PARTY-NOTICES.md doesn't name {part}");
    }
}

#[test]
fn the_licence_files_hold_the_official_texts() {
    let list = std::fs::read_to_string(repo().join("release/licence-texts.txt")).unwrap();
    let mut seen = 0;
    for l in list.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let f: Vec<&str> = l.split_whitespace().collect();
        let bytes = std::fs::read(repo().join(f[0])).unwrap();
        let at = bytes.windows(2).position(|w| w == b"\n\n").expect("a header, an empty line, then the text") + 2;
        let sum: String = Sha256::digest(&bytes[at..]).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(sum, f[1], "{}: the text after the header is not the one fetched from {}", f[0], f[2]);
        seen += 1;
    }
    assert_eq!(seen, 2);
    let cargo = std::fs::read_to_string(repo().join("Cargo.toml")).unwrap();
    assert!(cargo.contains("license = \"PolyForm-Noncommercial-1.0.0\""));
    assert!(std::fs::read_to_string(repo().join("LICENSE")).unwrap().starts_with("Required Notice: Copyright (c) 2026 "));
}
