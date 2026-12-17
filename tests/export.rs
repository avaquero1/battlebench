//! The public export (release/export.sh) and its scan (release/public.py scan): an export of HEAD passes; the same
//! tree with a private file, a private house bot or a personal line planted in it fails. The export is made with
//! `git archive`, so a copy of the code that is not a git repository of its own (an exported tree) skips these tests.
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn run(cmd: &mut Command) -> (bool, String) {
    let o = cmd.output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

/// True when the code is the top of its own git repository; otherwise says why the test is skipped.
fn in_git(test: &str) -> bool {
    let o = Command::new("git").arg("-C").arg(repo()).args(["rev-parse", "--show-toplevel"]).output();
    let top = o.ok().filter(|o| o.status.success()).map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
    let here = top.is_some_and(|t| t.canonicalize().ok() == repo().canonicalize().ok());
    if !here {
        eprintln!("{test}: skipped, this copy is not a git repository (release/export.sh exports a git revision)");
    }
    here
}

fn scan(tree: &Path) -> (bool, String) {
    run(Command::new("python3").arg("-I").arg(repo().join("release/public.py")).arg("scan").arg(tree))
}

fn export(name: &str) -> PathBuf {
    let tree = tmp(name);
    let (ok, out) = run(Command::new(repo().join("release/export.sh")).arg(&tree));
    assert!(ok, "the export of HEAD fails its scan:\n{out}");
    assert!(out.contains(", 0 findings ("), "{out}");
    tree
}

#[test]
fn an_export_of_head_passes_and_a_planted_private_file_fails() {
    if !in_git("export") {
        return;
    }
    let tree = export("export-head");
    for f in ["Cargo.toml", "LICENSE", "LICENSE-docs", "THIRD-PARTY-NOTICES.md", "src/engine.rs", "sandbox/quickjs.wasm", "pack/RULES.md", "js/house/lib.js"] {
        assert!(tree.join(f).is_file(), "{f} is not in the export");
    }
    for f in ["lanes/plan", "private", "evidence", "battlebench.local.json"] {
        assert!(!tree.join(f).exists(), "{f} is in the export");
    }
    assert!(std::fs::read_dir(tree.clone()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with("HANDOFF")));
    // the house bots release/public.txt leaves out are private: plant one if there is one
    let all = ["still", "wander", "rush", "strafe", "sniper", "hunter"];
    let private_bot = all.iter().find(|b| !tree.join(format!("js/house/{b}.js")).exists());
    let home = format!("/{}/{}/notes", "home", "someone");
    let mail = format!("{}@{}", "a.person", "mail-provider.net");
    let task = format!("20{}-01-02-{}-{}", "27", "some-task-name", "ab12");
    let ip = format!("{}.{}.{}.{}", 192, 168, 1, 20);
    // a public checkout has neither release/private.txt nor the private bots: there the scan only says "not in release/public.txt"
    let private_path = if repo().join("release/private.txt").is_file() { "a private path" } else { "not in release/public.txt" };
    let mut plants: Vec<(String, String, &str)> = vec![
        (format!("{}-step1.md", "HANDOFF"), "notes\n".into(), "not in release/public.txt"),
        (format!("{}/run.txt", "evidence"), "log\n".into(), private_path),
        ("lanes/plan/claude/lane.json".into(), "{}\n".into(), private_path),
        ("src/planted.rs".into(), format!("// see {home}\n"), "home folder"),
        ("pack/planted.md".into(), format!("write to {mail}\n"), "e-mail address"),
        ("tests/planted.rs".into(), format!("// {task}\n"), "task id"),
        ("tools/planted.sh".into(), format!("ssh {ip}\n"), "IP address"),
        ("prompts/planted.txt".into(), format!("see {}/x\n", "~/s".to_string() + "iren"), "private workspace path"),
        ("src/planted_step.rs".into(), format!("// {} 3: was 100\n", "step"), "build step"),
    ];
    if let Some(b) = private_bot {
        // the scan knows a private bot by its file in this repository; a public checkout has none, so the file is just not listed
        let why = if repo().join(format!("js/house/{b}.js")).exists() { "a private house bot" } else { "not in release/public.txt" };
        plants.push((format!("js/house/{b}.js"), "function tick() { return {}; }\n".into(), why));
    }
    if let Ok(terms) = std::fs::read_to_string(repo().join("release/private-terms.txt")) {
        let word = terms.lines().find(|l| !l.starts_with('#') && l.chars().all(|c| c.is_ascii_alphanumeric())).unwrap();
        plants.push(("viewer/planted.js".into(), format!("// by {word}\n"), "private word"));
    }
    for (path, body, why) in &plants {
        let p = tree.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        let (ok, out) = scan(&tree);
        assert!(!ok, "the scan passed with {path} planted:\n{out}");
        assert!(out.lines().any(|l| l.starts_with("FAIL") && l.contains(path.as_str()) && l.contains(why)), "{path}: no '{why}' finding:\n{out}");
        std::fs::remove_file(&p).unwrap();
    }
    let (ok, out) = scan(&tree);
    assert!(ok, "{out}");
    println!("export: {} plants, each caught", plants.len());
}

#[test]
fn the_export_refuses_a_folder_inside_the_repository() {
    if !in_git("export refuses") {
        return;
    }
    let (ok, out) = run(Command::new(repo().join("release/export.sh")).arg(repo().join("export-here")));
    assert!(!ok && out.contains("inside the repository"), "{out}");
    let _ = std::fs::remove_dir(repo().join("export-here"));
}
