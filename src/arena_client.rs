//! The `arena` client and the wire between it and the arena service (design 4.6, 2.7). Plain std only: the thin
//! `arena` binary (src/bin/arena.rs) is built from this file alone, so the model's box holds no engine, no map
//! generator and no house bot code. The client reads the files a command needs (tank.js, an opponent file, a record,
//! a played round), sends them with the arguments over a Unix socket, prints the answer and writes the files the answer
//! carries (a battle's record). The service never sees the model's file system.
//!
//! The wire: a message is `BBA1`, then a u32 count, then for each item a u32 key length, the key, a u32 value length
//! and the value (little-endian). Keys: `arg` (in order), `file:<name>` (request); `code`, `out`, `err`, `outdir`,
//! `file:<relative path>` (answer).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub type Msg = Vec<(String, Vec<u8>)>;

const MAGIC: &[u8; 4] = b"BBA1";
/// The most a message may carry (a record is about 1 MB).
pub const MAX_MSG: usize = 48 << 20;
/// The socket the client uses when neither `--socket` nor BB_ARENA_SOCKET says otherwise (the match runner's box binds it there).
pub const DEFAULT_SOCKET: &str = "/run/arena/arena.sock";

pub fn write_msg(w: &mut impl Write, m: &Msg) -> std::io::Result<()> {
    let mut buf = Vec::new();
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&(m.len() as u32).to_le_bytes());
    for (k, v) in m {
        buf.extend_from_slice(&(k.len() as u32).to_le_bytes());
        buf.extend_from_slice(k.as_bytes());
        buf.extend_from_slice(&(v.len() as u32).to_le_bytes());
        buf.extend_from_slice(v);
    }
    if buf.len() > MAX_MSG {
        return Err(std::io::Error::other(format!("message too large ({} bytes; at most {MAX_MSG})", buf.len())));
    }
    w.write_all(&buf)?;
    w.flush()
}

pub fn read_msg(r: &mut impl Read) -> std::io::Result<Msg> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
    let mut total = 0usize;
    let u32_ = |r: &mut dyn Read| -> std::io::Result<usize> {
        let mut b = [0u8; 4];
        r.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b) as usize)
    };
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(bad("not an arena message"));
    }
    let n = u32_(r)?;
    if n > 10_000 {
        return Err(bad("too many items"));
    }
    let mut m = Msg::new();
    for _ in 0..n {
        let kl = u32_(r)?;
        total += kl;
        if total > MAX_MSG {
            return Err(bad("message too large"));
        }
        let mut k = vec![0u8; kl];
        r.read_exact(&mut k)?;
        let vl = u32_(r)?;
        total += vl;
        if total > MAX_MSG {
            return Err(bad("message too large"));
        }
        let mut v = vec![0u8; vl];
        r.read_exact(&mut v)?;
        m.push((String::from_utf8(k).map_err(|_| bad("key is not UTF-8"))?, v));
    }
    Ok(m)
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn read_file(path: &Path, what: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{what} {}: {e}", path.display()))
}

/// The files of a record or round folder (not its subfolders), keyed `file:<prefix>/<name>`.
fn folder(m: &mut Msg, dir: &Path, prefix: &str) -> Result<(), String> {
    let dir = if dir.is_file() { dir.parent().unwrap_or(Path::new(".")).to_path_buf() } else { dir.to_path_buf() };
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut names: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file()).collect();
    names.sort();
    for p in names {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        m.push((format!("file:{prefix}/{name}"), read_file(&p, "record file")?));
    }
    Ok(())
}

/// The request for `args` (the words after `arena`): the arguments, plus the files the command needs.
pub fn request(args: &[String]) -> Result<Msg, String> {
    let mut m: Msg = args.iter().map(|a| ("arg".to_string(), a.as_bytes().to_vec())).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let script = PathBuf::from(arg(args, "--script").unwrap_or("tank.js".into()));
    let rounds = PathBuf::from(arg(args, "--rounds").unwrap_or("rounds".into()));
    match cmd {
        "check" | "battle" | "series" | "ghost" => m.push(("file:script".into(), read_file(&script, "your script")?)),
        _ => {}
    }
    if let Some(vs) = arg(args, "--vs") {
        if vs.ends_with(".js") || vs.contains('/') {
            m.push(("file:vs".into(), read_file(Path::new(&vs), "the opponent")?));
        }
    }
    match cmd {
        "show" | "view" => {
            let rec = args.get(1).filter(|a| !a.starts_with("--")).ok_or(format!("arena {cmd} <record folder> --tick T"))?;
            folder(&mut m, Path::new(rec), "record")?;
        }
        "ghost" | "map" => {
            if let Some(k) = arg(args, "--round") {
                if cmd == "ghost" || arg(args, "--seed").is_none() {
                    // a round of several battles has a folder a battle (rounds/K/B, --battle B, default 1; every
                    // battle of a round has the same map); a round of one battle is its own record
                    let round = rounds.join(&k);
                    let rec = match arg(args, "--battle") {
                        Some(b) => round.join(b),
                        None if round.join("1").is_dir() => round.join("1"),
                        None => round,
                    };
                    folder(&mut m, &rec, "round")?;
                }
            }
        }
        _ => {}
    }
    Ok(m)
}

/// Prints an answer and writes the files it carries (under `--out`, else the folder the service named). Returns the
/// exit code.
pub fn apply(args: &[String], answer: &Msg) -> i32 {
    let get = |k: &str| answer.iter().find(|(key, _)| key == k).map(|(_, v)| String::from_utf8_lossy(v).to_string());
    let mut files: BTreeMap<String, &Vec<u8>> = BTreeMap::new();
    for (k, v) in answer {
        if let Some(name) = k.strip_prefix("file:") {
            files.insert(name.to_string(), v);
        }
    }
    let mut code: i32 = get("code").and_then(|c| c.parse().ok()).unwrap_or(1);
    if !files.is_empty() {
        let dir = PathBuf::from(arg(args, "--out").or(get("outdir")).unwrap_or("practice/battle".into()));
        for (name, body) in files {
            let rel = Path::new(&name);
            if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                eprintln!("arena: refused a file name from the service: {name:?}");
                code = 1;
                continue;
            }
            let p = dir.join(rel);
            let ok = p.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&p, body));
            if let Err(e) = ok {
                eprintln!("arena: {}: {e}", p.display());
                code = 1;
            }
        }
    }
    if let Some(out) = get("out") {
        let _ = std::io::stdout().write_all(out.as_bytes());
    }
    if let Some(err) = get("err") {
        if !err.is_empty() {
            eprintln!("{}", err.trim_end());
        }
    }
    code
}

/// Sends a request to the service on `socket` and returns its answer.
pub fn call(socket: &Path, req: &Msg) -> Result<Msg, String> {
    let mut s = std::os::unix::net::UnixStream::connect(socket).map_err(|e| format!("arena: can't reach the practice arena at {}: {e}", socket.display()))?;
    write_msg(&mut s, req).map_err(|e| format!("arena: {e}"))?;
    let _ = s.shutdown(std::net::Shutdown::Write);
    read_msg(&mut s).map_err(|e| format!("arena: the arena's answer broke off: {e}"))
}

/// The socket to use: `--socket`, else BB_ARENA_SOCKET, else the default.
pub fn socket_of(args: &[String]) -> PathBuf {
    arg(args, "--socket").or(std::env::var("BB_ARENA_SOCKET").ok()).map(PathBuf::from).unwrap_or(PathBuf::from(DEFAULT_SOCKET))
}

/// The whole client: `args` are the words after `arena` (or `["budget"]`). Returns the exit code.
pub fn main_with(args: Vec<String>, handler: &dyn Fn(&Msg) -> Result<Msg, String>) -> i32 {
    let req = match request(&args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("arena: {e}");
            return 1;
        }
    };
    match handler(&req) {
        Ok(answer) => apply(&args, &answer),
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
