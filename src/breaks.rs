//! The break story: what each side did in the build and in each break, read from its own tool calls, for the stat
//! sheet (src/sheet.rs). No model is called, no clock is read and nothing is guessed: each part of a tool call is
//! sorted by fixed rules into one of the kinds in `KINDS`, and a part that no rule fits is listed under "other" with
//! its command.
//!
//! - **The tool log** is each turn's `phases/<phase>/lane.out` (lanes/README.md): Claude Code's stream-json (each tool
//!   result carries a timestamp) or a lane's plain `{"type":"tool_use",...}` lines (Codex: no times; the neutral harness:
//!   `t`, when the call ended, and `r`, the request that asked for it).
//! - **Times.** A tool call's time runs from the end of the request that asked for it (the `t` of that request in the
//!   phase's ledger) to its result's timestamp. The time between a result (or the phase's start) and the end of the
//!   next request is the model's: "thinking", which also holds writing its answer. With no timestamps, times are null.
//!   A turn counts only its own requests (a retry shares its phase's ledger, so the main turn stops where the retry
//!   starts), and the time the phase's clock was stopped (a pause or a hold: from the ledger's `pause-start` to the
//!   runner's next `lane started` line) is not anyone's time. A turn with no tool calls thinks from its start to its
//!   last request.
//! - **Money and tokens** of a retry row are its own part: the phase's ledger is shared, so each row's figures are
//!   the phase's total so far, and `own_ledgers` takes the earlier row's away.
//! - **Battles** come from the side's arena log when its lines carry a time and a kind (the arena writes them since
//!   this module), tied to the phase that had started last. An older log has no times: then the battles are counted
//!   from the commands (`battle` 1, `ghost` 1, `series` 2 × maps), with simple `for X in a b c` loops expanded.
//! - **Lines changed** are counted between the script the side handed in at the phase before and at this phase.
//!
//! The kinds are counted per part of a shell command (split at `;`, `&&`, `||`, `|` and new lines, outside quotes).
//! A part after `|` only filters the output before it and is not counted, unless it runs code (python, node). A call's
//! time goes to its first kind in the order of `KINDS`; it is never split. Each other kind of that call records that
//! its time is counted there (`timed_under`), and the sheet says so on its row.
//!
//! **The story** is one short line: the top `STORY_KINDS` kinds, ranked by the time of the calls they are part of (a
//! call of several kinds counts for each; with no times, by calls), with their counts. Bookkeeping (saving copies,
//! notes, budget checks) is left out of the line. Lists of files and opponents are
//! in the JSON and the sheet's folded table, not in the line.

use serde_json::{json, Map as JMap, Value};
use std::collections::BTreeMap;
use std::path::Path;

use crate::diag;
use crate::hostfile::read_host_text;

/// The longest break note the task asks for, in words (pack/TASK.md item 6).
pub const NOTE_WORDS_MAX: usize = 80;
/// The most characters of a note the sheet shows.
pub const NOTE_CHARS_SHOWN: usize = 1200;
/// The six house bots of v1 by name (the public copy of the code has only some of them, but a record names any).
pub const HOUSE_NAMES: [&str; 6] = ["still", "wander", "rush", "strafe", "sniper", "hunter"];
const READ_MAX: u64 = 256 << 20;
/// The arena's first line says this when its battle lines carry their time and kind (an arena that played none still
/// tells the sheet that there were none).
pub const LOG_SAYS_KIND: &str = "counts practice battles, with their time and kind";
const OTHER_MAX: usize = 30;
/// How many kinds the story line names.
pub const STORY_KINDS: usize = 5;
const CMD_SHOWN: usize = 160;

/// The kinds of activity, in the order a call's time is given to them: (key, what the sheet calls it).
pub const KINDS: &[(&str, &str)] = &[
    ("selfplay", "Self-play: battles against its own files"),
    ("practice", "Practice battles against the house bots"),
    ("ghost", "Ghost battles (the enemy's recorded path)"),
    ("own_code", "Its own simulators and analysis scripts"),
    ("test", "Tests of its script"),
    ("edit", "Edits to tank.js"),
    ("record", "Reading the round's record"),
    ("files", "Reading files and practice records"),
    ("save", "Saving copies of its script and code"),
    ("notes", "Writing its notes"),
    ("budget", "Checking its budget"),
    ("wait", "Waiting for a run in the background"),
    ("other", "Other"),
];

fn kind_at(k: &str) -> usize {
    KINDS.iter().position(|(key, _)| *key == k).unwrap_or(KINDS.len() - 1)
}

// ---- time ----------------------------------------------------------------------------------------------------

/// Seconds since the epoch of `YYYY-MM-DDTHH:MM:SS[.fff]Z` (UTC only).
pub fn parse_iso(s: &str) -> Option<f64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || !s.ends_with('Z') {
        return None;
    }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let frac = &s[19..s.len() - 1];
    let ms = if frac.is_empty() {
        0.0
    } else {
        let f = frac.strip_prefix('.')?;
        if f.is_empty() || !f.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        format!("0.{f}").parse::<f64>().ok()?
    };
    // days from the civil date (the days-from-civil algorithm)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + se) as f64 + ms)
}

/// `YYYY-MM-DDTHH:MM:SS.fffZ` of seconds since the epoch.
pub fn iso_ms(unix: f64) -> String {
    let ms_all = (unix * 1000.0).round() as i64;
    let (s, ms) = (ms_all.div_euclid(1000), ms_all.rem_euclid(1000));
    let (days, rem) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ---- the arena log -------------------------------------------------------------------------------------------

/// What a battle request played against: the opponent's kind and name.
#[derive(Clone, Debug, PartialEq)]
pub enum Against {
    House(String),
    File(String),
    Ghost(u64),
}

/// The arena's log line for a request that played battles. It starts as the older line did (`arena: played N
/// battles`, which the season report counts), then says when and what: `at <time>: series vs house bot hunter`,
/// `battle vs file versions/v5.js`, or `ghost of round 2`.
pub fn arena_line(played: u64, cmd: &str, against: Option<&Against>, at: f64) -> String {
    let what = match against {
        Some(Against::House(n)) => format!(" vs house bot {}", clean(n)),
        Some(Against::File(n)) => format!(" vs file {}", clean(n)),
        Some(Against::Ghost(k)) => format!(" of round {k}"),
        None => String::new(),
    };
    format!("arena: played {played} {} at {}: {}{what}", if played == 1 { "battle" } else { "battles" }, iso_ms(at), clean(cmd))
}

/// A name as one short line: control characters become spaces, at most 200 characters.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect()
}

/// One line of an arena log that counts battles.
#[derive(Clone, Debug, PartialEq)]
pub struct Played {
    pub n: u64,
    /// When it ended (older logs: none).
    pub at: Option<f64>,
    pub cmd: String,
    pub against: Option<Against>,
}

/// The battle lines of an arena log, old and new.
pub fn arena_log(text: &str) -> Vec<Played> {
    let mut out = vec![];
    for l in text.lines() {
        let Some(rest) = l.strip_prefix("arena: played ") else { continue };
        let Some((n, rest)) = rest.split_once(' ') else { continue };
        let Ok(n) = n.parse::<u64>() else { continue };
        let mut p = Played { n, at: None, cmd: String::new(), against: None };
        if let Some(r) = rest.strip_prefix("battles at ").or_else(|| rest.strip_prefix("battle at ")) {
            if let Some((t, what)) = r.split_once(": ") {
                p.at = parse_iso(t);
                let (cmd, tail) = what.split_once(' ').unwrap_or((what, ""));
                p.cmd = cmd.to_string();
                p.against = if let Some(n) = tail.strip_prefix("vs house bot ") {
                    Some(Against::House(n.to_string()))
                } else if let Some(n) = tail.strip_prefix("vs file ") {
                    Some(Against::File(n.to_string()))
                } else {
                    tail.strip_prefix("of round ").and_then(|k| k.trim().parse().ok()).map(Against::Ghost)
                };
            }
        }
        out.push(p);
    }
    out
}

// ---- the tool log --------------------------------------------------------------------------------------------

/// One tool call, with its times when the log has them.
#[derive(Clone, Debug)]
pub struct Call {
    pub name: String,
    pub input: Value,
    pub failed: bool,
    /// Which model message asked for it (calls asked together share it).
    pub msg: usize,
    pub result_at: Option<f64>,
    /// When the call started, for a lane that says so (Codex's `s`).
    pub started_at: Option<f64>,
}

/// The tool calls of a lane's output, in order.
pub fn calls(text: &str) -> Vec<Call> {
    let mut out: Vec<Call> = vec![];
    let mut by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut msg_ids: Vec<String> = vec![];
    let mut plain = 0usize;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("tool_use") => {
                // a lane's plain line: one call per line. The neutral harness gives each the time the call ended (`t`) and the
                // request that asked for it (`r`: the calls of one reply are one message); Codex the time it started (`s`)
                // and ended (`t`); older lines have none
                let msg = v["r"].as_u64().map_or(1_000_000 + plain, |r| 2_000_000 + r as usize);
                let at = |k: &str| v[k].as_str().and_then(parse_iso);
                out.push(Call { name: v["name"].as_str().unwrap_or("").into(), input: v["input"].clone(), failed: v["is_error"] == true, msg, result_at: at("t"), started_at: at("s") });
                plain += 1;
            }
            Some("assistant") => {
                let mid = v["message"]["id"].as_str().unwrap_or("").to_string();
                if msg_ids.last() != Some(&mid) || mid.is_empty() {
                    msg_ids.push(mid);
                }
                let msg = msg_ids.len() - 1;
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                    let id = b["id"].as_str().unwrap_or("").to_string();
                    if !id.is_empty() && by_id.contains_key(&id) {
                        continue;
                    }
                    if !id.is_empty() {
                        by_id.insert(id, out.len());
                    }
                    out.push(Call { name: b["name"].as_str().unwrap_or("").into(), input: b["input"].clone(), failed: false, msg, result_at: None, started_at: None });
                }
            }
            Some("user") => {
                let at = v["timestamp"].as_str().and_then(parse_iso);
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
                    if let Some(&i) = b["tool_use_id"].as_str().and_then(|id| by_id.get(id)) {
                        out[i].failed |= b["is_error"] == true;
                        if out[i].result_at.is_none() {
                            out[i].result_at = at;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

// ---- shell commands ------------------------------------------------------------------------------------------

/// One simple command of a shell line.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub text: String,
    /// A here-document's body that this part opens.
    pub body: String,
    /// It reads the output of the part before it (`|`).
    pub piped: bool,
}

/// Splits a line at `;`, `&&`, `||`, `|` and `&` outside quotes. Returns (part, came after a pipe).
fn split_line(line: &str) -> Vec<(String, bool)> {
    let mut out = vec![];
    let (mut cur, mut piped) = (String::new(), false);
    let (mut sq, mut dq) = (false, false);
    let ch: Vec<char> = line.chars().collect();
    let mut i = 0;
    let push = |cur: &mut String, piped: bool, out: &mut Vec<(String, bool)>| {
        let t = cur.trim();
        if !t.is_empty() {
            out.push((t.to_string(), piped));
        }
        cur.clear();
    };
    while i < ch.len() {
        let c = ch[i];
        let next = ch.get(i + 1).copied();
        if c == '\\' && !sq {
            cur.push(c);
            if let Some(n) = next {
                cur.push(n);
            }
            i += 2;
            continue;
        }
        if c == '\'' && !dq {
            sq = !sq;
        } else if c == '"' && !sq {
            dq = !dq;
        } else if !sq && !dq {
            let prev = if i > 0 { ch[i - 1] } else { ' ' };
            if (c == '&' && next == Some('&')) || (c == '|' && next == Some('|')) {
                push(&mut cur, piped, &mut out);
                piped = false;
                i += 2;
                continue;
            }
            if c == ';' || (c == '&' && prev != '>' && next != Some('>') && prev != '<') {
                push(&mut cur, piped, &mut out);
                piped = false;
                i += 1;
                continue;
            }
            if c == '|' && prev != '>' {
                push(&mut cur, piped, &mut out);
                piped = true;
                i += 1;
                continue;
            }
        }
        cur.push(c);
        i += 1;
    }
    push(&mut cur, piped, &mut out);
    out
}

fn heredoc_word(line: &str) -> Option<String> {
    // a `<<` outside quotes (not `<<<`)
    let (mut sq, mut dq) = (false, false);
    let b: Vec<char> = line.chars().collect();
    for i in 0..b.len() {
        match b[i] {
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            '<' if !sq && !dq && b.get(i + 1) == Some(&'<') && b.get(i + 2) != Some(&'<') && (i == 0 || b[i - 1] != '<') => {
                let rest: String = b[i + 2..].iter().collect();
                let rest = rest.trim_start_matches('-').trim_start();
                let d: String = rest.trim_start_matches(['\'', '"', '\\']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                return (!d.is_empty()).then_some(d);
            }
            _ => {}
        }
    }
    None
}

/// The simple commands of a shell command, here-document bodies attached to the part that opens them.
pub fn parts(cmd: &str) -> Vec<Part> {
    let mut out = vec![];
    let lines: Vec<&str> = cmd.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let mut body = String::new();
        let d = heredoc_word(line);
        if let Some(d) = &d {
            while i < lines.len() && lines[i].trim() != d {
                body.push_str(lines[i]);
                body.push('\n');
                i += 1;
            }
            i += 1;
        }
        for (text, piped) in split_line(line) {
            let b = if d.is_some() && text.contains("<<") { std::mem::take(&mut body) } else { String::new() };
            out.push(Part { text, body: b, piped });
        }
    }
    out
}

/// The words of a part, quotes taken off (no other expansion).
fn words(s: &str) -> Vec<String> {
    let mut out = vec![];
    let (mut cur, mut sq, mut dq, mut any) = (String::new(), false, false, false);
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\'' if !dq => {
                sq = !sq;
                any = true;
            }
            '"' if !sq => {
                dq = !dq;
                any = true;
            }
            '\\' if !sq => {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !sq && !dq => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    out
}

/// Shell parts with simple `for VAR in w1 w2 ...; do ...; done` loops expanded (literal words only; a loop over a
/// glob or a command is left as it is, once). Returns each part with how many times it ran in a row of copies.
pub fn expanded(cmd: &str) -> Vec<Part> {
    let mut out = vec![];
    let mut stack: Vec<(String, Vec<String>)> = vec![];
    for p in parts(cmd) {
        let w = words(&p.text);
        let w: Vec<&str> = w.iter().map(String::as_str).skip_while(|x| matches!(*x, "do" | "then" | "else" | "{" | "(")).collect();
        if w.first() == Some(&"for") && w.get(2) == Some(&"in") {
            let list: Vec<String> = w[3..].iter().map(|x| x.to_string()).collect();
            let literal = !list.is_empty() && list.iter().all(|x| !x.contains(['$', '*', '?', '[', '`', '(', '{']));
            stack.push((w[1].to_string(), if literal { list } else { vec![] }));
            continue;
        }
        if w.first() == Some(&"done") {
            stack.pop();
            continue;
        }
        // every combination of the loops' words (at most 1000 copies)
        let mut copies: Vec<String> = vec![p.text.clone()];
        for (var, list) in &stack {
            if list.is_empty() {
                continue;
            }
            let mut next = vec![];
            for c in &copies {
                for x in list {
                    next.push(c.replace(&format!("${{{var}}}"), x).replace(&format!("${var}"), x));
                }
            }
            if next.len() > 1000 {
                break;
            }
            copies = next;
        }
        for c in copies {
            out.push(Part { text: c, body: p.body.clone(), piped: p.piped });
        }
    }
    out
}

// ---- sorting a part ------------------------------------------------------------------------------------------

/// One thing a part did.
#[derive(Clone, Debug, PartialEq)]
pub struct Act {
    pub kind: &'static str,
    /// Battles for a battle kind, else 1.
    pub n: u64,
    /// The bot or file battled, the code file written or run (`inline python3` for code with no file), the command for
    /// `other`.
    pub name: Option<String>,
    /// For own code: "wrote" or "ran".
    pub how: Option<&'static str>,
}

fn act(kind: &'static str, name: Option<String>) -> Act {
    Act { kind, n: 1, name, how: None }
}

fn short(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > CMD_SHOWN {
        one.chars().take(CMD_SHOWN - 1).collect::<String>() + "…"
    } else {
        one
    }
}

/// A path as the model wrote it, without `/work/` or `./` in front.
fn rel(p: &str) -> String {
    let p = p.trim_matches(|c| c == '"' || c == '\'');
    p.strip_prefix("/work/").or(p.strip_prefix("./")).unwrap_or(p).to_string()
}

fn file_name(p: &str) -> String {
    rel(p).rsplit('/').next().unwrap_or("").to_string()
}

fn is_code(p: &str) -> bool {
    let f = file_name(p);
    [".js", ".mjs", ".cjs", ".ts", ".py", ".sh"].iter().any(|e| f.ends_with(e)) && f != "tank.js"
}

fn is_note(p: &str) -> bool {
    let r = rel(p);
    r.starts_with("notes/") || r == "MEMORY.md" || r.ends_with("/MEMORY.md")
}

fn is_task_output(p: &str) -> bool {
    p.contains("/tasks/") && p.ends_with(".output")
}

fn reads_record(part: &str, body: &str) -> bool {
    let s = diag::part_step(part, body);
    s.reads_all || !s.reads.is_empty()
}

const READERS: &[&str] = &[
    "cat", "head", "tail", "grep", "egrep", "rg", "awk", "sed", "less", "more", "wc", "diff", "cmp", "ls", "find", "jq", "sort", "uniq", "cut", "file", "stat", "tree", "column", "nl", "od", "xxd", "md5sum", "sha256sum", "du", "paste", "tr", "comm",
];
const GLUE: &[&str] = &["cd", "echo", "printf", "true", "false", ":", "export", "set", "unset", "mkdir", "pwd", "fi", "esac", "}", ")", "exit", "wait", "clear", "if", "else", "return", "local", "shopt", "trap"];

/// What one shell part did. A part may do two things (code that writes tank.js is an edit, not analysis).
pub fn sort_part(p: &Part) -> Vec<Act> {
    let w = words(&p.text);
    // the command word, after variable settings and wrappers
    let mut at = 0;
    while at < w.len() {
        let x = w[at].as_str();
        if x.contains('=') && !x.starts_with('-') && !x.starts_with('=') {
            at += 1;
        } else if matches!(x, "sudo" | "env" | "command" | "exec" | "nohup" | "time" | "then" | "do" | "else" | "(" | "{" | "!" | "builtin") {
            at += 1;
        } else if x == "timeout" {
            at += 1;
            while at < w.len() && w[at].starts_with('-') {
                at += if matches!(w[at].as_str(), "-s" | "-k" | "--signal" | "--kill-after") { 2 } else { 1 };
            }
            at += 1; // the duration
        } else if x == "nice" || x == "ionice" {
            at += 1;
            while at < w.len() && w[at].starts_with('-') {
                at += if matches!(w[at].as_str(), "-n" | "-c") { 2 } else { 1 };
            }
        } else {
            break;
        }
    }
    let Some(cmd_word) = w.get(at) else { return vec![] };
    if cmd_word.starts_with('#') {
        return vec![]; // a comment
    }
    let cmd = cmd_word.rsplit('/').next().unwrap_or("").to_string();
    let args: Vec<&str> = w[at + 1..].iter().map(String::as_str).collect();
    let runs_code = matches!(cmd.as_str(), "node" | "python" | "python3" | "qjs" | "deno" | "bun" | "tsx" | "ts-node");
    if p.piped && !runs_code && cmd != "tee" {
        return vec![]; // a filter of the output before it
    }
    let step = diag::part_step(&p.text, &p.body);
    if step.edits {
        let mut v = vec![act("edit", Some("tank.js".into()))];
        if cmd == "cp" && args.last().is_some_and(|a| rel(a).starts_with("versions/")) {
            v.push(act("save", args.last().map(|a| file_name(a))));
        }
        return v;
    }
    // a redirection into a file: what the file is
    let target = redirect_target(&p.text);
    if cmd != "arena" && target.as_deref().is_some_and(is_code) {
        return vec![Act { kind: "own_code", n: 1, name: target.map(|t| rel(&t)), how: Some("wrote") }];
    }
    match cmd.as_str() {
        "arena" => {
            let sub = args.first().copied().unwrap_or("");
            let opt = |name: &str| args.windows(2).find(|x| x[0] == name).map(|x| x[1].to_string());
            match sub {
                "battle" | "series" | "ghost" => {
                    let n = if sub == "series" { 2 * opt("--maps").and_then(|m| m.parse::<u64>().ok()).unwrap_or(20) } else { 1 };
                    if sub == "ghost" {
                        let k = opt("--round").unwrap_or_else(|| "?".into());
                        return vec![Act { kind: "ghost", n, name: Some(format!("round {k}")), how: None }];
                    }
                    let vs = opt("--vs").unwrap_or_default();
                    if HOUSE_NAMES.contains(&vs.as_str()) {
                        vec![Act { kind: "practice", n, name: Some(vs), how: None }]
                    } else if !vs.is_empty() && !vs.contains('$') && !vs.contains('`') {
                        vec![Act { kind: "selfplay", n, name: Some(rel(&vs)), how: None }]
                    } else {
                        vec![act("other", Some(short(&p.text)))]
                    }
                }
                "check" => vec![act("test", Some("arena check".into()))],
                "show" | "view" | "map" => vec![act(if reads_record(&p.text, "") || opt("--round").is_some() { "record" } else { "files" }, None)],
                "budget" => vec![act("budget", None)],
                _ => vec![act("other", Some(short(&p.text)))],
            }
        }
        "budget" => vec![act("budget", None)],
        "tsc" => vec![act("test", Some("tsc".into()))],
        _ if runs_code => {
            // node --check / -c: a syntax check
            if cmd == "node" && args.iter().any(|a| *a == "--check" || *a == "-c") {
                return vec![act("test", Some("node --check".into()))];
            }
            let inline = args.iter().any(|a| matches!(*a, "-" | "-c" | "-e" | "-p" | "--eval" | "--print")) || (args.iter().all(|a| a.starts_with('-')) && (!p.body.is_empty() || p.piped));
            if inline {
                return vec![Act { kind: "own_code", n: 1, name: Some(format!("inline {cmd}")), how: Some("ran") }];
            }
            match args.iter().find(|a| !a.starts_with('-')) {
                Some(f) if file_name(f) == "tank.js" => vec![act("test", Some(format!("{cmd} tank.js")))],
                Some(f) => vec![Act { kind: "own_code", n: 1, name: Some(rel(f)), how: Some("ran") }],
                None => vec![act("other", Some(short(&p.text)))],
            }
        }
        "bash" | "sh" if args.first().is_some_and(|a| !a.starts_with('-') && is_code(a)) => vec![Act { kind: "own_code", n: 1, name: Some(rel(args[0])), how: Some("ran") }],
        "sleep" => vec![act("wait", None)],
        "cp" | "mv" | "rsync" | "install" => {
            let srcs: Vec<&str> = args.iter().copied().filter(|a| !a.starts_with('-')).collect();
            let to = srcs.last().map(|t| rel(t)).unwrap_or_default();
            let from = &srcs[..srcs.len().saturating_sub(1)];
            if from.iter().any(|a| file_name(a) == "tank.js" || is_code(a)) || to.starts_with("versions/") || to == "versions" {
                vec![act("save", Some(to))]
            } else if is_code(&to) {
                vec![Act { kind: "own_code", n: 1, name: Some(to), how: Some("wrote") }]
            } else {
                vec![act("other", Some(short(&p.text)))]
            }
        }
        "tee" | "cat" | "echo" | "printf" if target.is_some() => {
            let t = target.unwrap_or_default();
            if is_note(&t) {
                vec![act("notes", Some(rel(&t)))]
            } else if is_code(&t) {
                vec![Act { kind: "own_code", n: 1, name: Some(rel(&t)), how: Some("wrote") }]
            } else {
                vec![act("other", Some(short(&p.text)))]
            }
        }
        "cat" | "tail" | "head" if args.iter().any(|a| is_task_output(a)) => vec![act("wait", None)],
        c if READERS.contains(&c) => vec![act(if reads_record(&p.text, "") { "record" } else { "files" }, None)],
        c if GLUE.contains(&c) => vec![],
        _ => vec![act("other", Some(short(&p.text)))],
    }
}

/// The file a part writes with `>` or `>>` (not a descriptor, not /dev/null).
fn redirect_target(part: &str) -> Option<String> {
    let w = words(part);
    let mut it = w.iter().peekable();
    while let Some(x) = it.next() {
        let t = if x == ">" || x == ">>" || x == "1>" {
            it.peek().map(|s| s.to_string())
        } else if let Some(t) = x.strip_prefix(">>").or_else(|| x.strip_prefix('>')) {
            (!t.is_empty() && !t.starts_with('&')).then(|| t.to_string())
        } else {
            None
        };
        if let Some(t) = t {
            if t != "/dev/null" && !t.starts_with('&') {
                return Some(t);
            }
        }
    }
    None
}

/// What one tool call did.
pub fn sort_call(c: &Call) -> Vec<Act> {
    let command = match &c.input["command"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    };
    if let Some(cmd) = command {
        let acts: Vec<Act> = expanded(&cmd).iter().flat_map(sort_part).collect();
        return if acts.is_empty() { vec![act("other", Some(short(&cmd)))] } else { acts };
    }
    let name = c.name.to_ascii_lowercase();
    let path = ["file_path", "path", "notebook_path"].iter().find_map(|k| c.input[*k].as_str()).unwrap_or("").to_string();
    let pattern = c.input["pattern"].as_str().unwrap_or("");
    match name.as_str() {
        "edit" | "write" | "multiedit" | "notebookedit" | "str_replace_editor" | "write_file" | "edit_file" | "apply_patch" => {
            if diag::is_script(&path) {
                if c.failed {
                    vec![act("other", Some(format!("{} tank.js (failed)", c.name)))]
                } else {
                    vec![act("edit", Some("tank.js".into()))]
                }
            } else if is_note(&path) {
                vec![act("notes", Some(rel(&path)))]
            } else if is_code(&path) {
                vec![Act { kind: "own_code", n: 1, name: Some(rel(&path)), how: Some("wrote") }]
            } else {
                vec![act("other", Some(format!("{} {}", c.name, short(&rel(&path)))))]
            }
        }
        "read" | "grep" | "glob" | "ls" | "view" | "read_file" | "list_dir" => {
            if is_task_output(&path) {
                vec![act("wait", None)]
            } else if path.contains("rounds/") || pattern.contains("rounds/") {
                vec![act("record", None)]
            } else {
                vec![act("files", None)]
            }
        }
        "taskoutput" | "bashoutput" | "killshell" | "taskstop" => vec![act("wait", None)],
        _ => vec![act("other", Some(c.name.clone()))],
    }
}

// ---- one phase -----------------------------------------------------------------------------------------------

#[derive(Default, Clone)]
struct KindSum {
    calls: u64,
    parts: u64,
    /// the time of the calls whose time this kind got
    secs: f64,
    /// the time of every call this kind is part of (a call of several kinds counts for each)
    in_calls: f64,
    /// calls of this kind whose time went to another kind, by that kind
    under: BTreeMap<usize, u64>,
    first: usize,
}

/// The time from `a` to `b` that the phase's clock ran: the overlap with each stop taken away.
fn active(a: f64, b: f64, stops: &[(f64, f64)]) -> f64 {
    let stopped: f64 = stops.iter().map(|&(s, e)| (b.min(e) - a.max(s)).max(0.0)).sum();
    (b - a - stopped).max(0.0)
}

/// When a phase's clock was stopped: from each `pause-start` line of its ledger (a pause or a hold) to the runner's
/// next `lane started` line for this side and phase (runner.log), a later second than the pause's (both logs give whole
/// seconds, and the launch the pause cut often started in the same second). A pause with no such line lasts its share
/// of `paused_s` (the turn's own row).
pub fn stops(dir: &Path, slot: &str, phase: &str, ledger: &str, window: (Option<f64>, Option<f64>), paused_s: f64) -> Vec<(f64, f64)> {
    let inside = |t: f64| window.0.is_none_or(|s| t >= s - 1.0) && window.1.is_none_or(|u| t < u);
    let pauses: Vec<f64> = ledger.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["type"] == "pause-start").filter_map(|v| v["t"].as_str().and_then(parse_iso)).filter(|&t| inside(t)).collect();
    if pauses.is_empty() {
        return vec![];
    }
    let log = read_host_text(dir, "runner.log", READ_MAX).unwrap_or_default();
    let (main, retry) = (format!("side {slot} {phase}: "), format!("side {slot} {phase} retry: "));
    let starts: Vec<f64> = log
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(_, m)| (m.starts_with(&main) || m.starts_with(&retry)) && m.contains(": lane started"))
        .filter_map(|(at, _)| parse_iso(at))
        .collect();
    let mut out: Vec<(f64, Option<f64>)> = pauses.iter().map(|&p| (p, starts.iter().copied().filter(|&s| s > p).fold(None, |m: Option<f64>, s| Some(m.map_or(s, |m| m.min(s)))))).collect();
    let open = out.iter().filter(|o| o.1.is_none()).count();
    let known: f64 = out.iter().filter_map(|o| o.1.map(|e| e - o.0)).sum();
    let share = if open > 0 { (paused_s - known).max(0.0) / open as f64 } else { 0.0 };
    out.iter_mut().map(|o| (o.0, o.1.unwrap_or(o.0 + share))).collect()
}

/// Times of each call: (thinking before it, its own time), from the ledger's request ends and the results' times, with
/// the clock's stops taken out.
fn times(calls: &[Call], requests: &[f64], start: Option<f64>, stops: &[(f64, f64)]) -> Vec<(Option<f64>, Option<f64>)> {
    if calls.iter().any(|c| c.started_at.is_some()) {
        return spans(calls, start, stops);
    }
    let mut out = vec![(None, None); calls.len()];
    let mut boundary = start;
    let mut i = 0;
    while i < calls.len() {
        let j = (i..calls.len()).take_while(|&j| calls[j].msg == calls[i].msg).last().unwrap_or(i);
        let first_result = calls[i..=j].iter().filter_map(|c| c.result_at).fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))));
        let asked = first_result.and_then(|r| requests.iter().copied().filter(|&q| q <= r && boundary.is_none_or(|b| q >= b - 0.001)).fold(None, |m: Option<f64>, q| Some(m.map_or(q, |m| m.max(q)))));
        if let (Some(q), Some(b)) = (asked, boundary) {
            out[i].0 = Some(active(b, q, stops));
        }
        let mut prev = asked;
        for (k, c) in calls.iter().enumerate().take(j + 1).skip(i) {
            if let (Some(r), Some(p)) = (c.result_at, prev) {
                out[k].1 = Some(active(p, r, stops));
                prev = Some(r.max(p));
            }
        }
        if let Some(p) = prev {
            boundary = Some(p);
        }
        i = j + 1;
    }
    out
}

/// Times of each call for a lane that says when each call started and ended (Codex). Codex runs a command while the
/// reply that asked for it is still streaming, so the requests' ends can't split thinking from tool time; the calls'
/// own times do. In the order the calls started: the time since the last call ended (or the phase started) is
/// thinking, a call's own time runs from its start (or from the end of a call it overlapped) to its end, so no second
/// is counted twice. A call with no end (the cut came while it ran) is not timed.
fn spans(calls: &[Call], start: Option<f64>, stops: &[(f64, f64)]) -> Vec<(Option<f64>, Option<f64>)> {
    let mut out = vec![(None, None); calls.len()];
    let mut timed: Vec<(usize, f64, f64)> = calls.iter().enumerate().filter_map(|(i, c)| Some((i, c.started_at?, c.result_at?))).collect();
    timed.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut cursor = start;
    for (i, s, r) in timed {
        if let Some(c) = cursor.filter(|&c| s > c) {
            out[i].0 = Some(active(c, s, stops));
        }
        let from = cursor.map_or(s, |c| c.max(s));
        out[i].1 = Some(if r > from { active(from, r, stops) } else { 0.0 });
        cursor = Some(cursor.map_or(r, |c| c.max(r)));
    }
    out
}

/// The inputs of one phase of one side, read from the match folder.
pub struct PhaseIn<'a> {
    pub dir: &'a Path,
    pub slot: &'a str,
    /// `build`, `break-k` (with `-retry` for a retry turn's own folder).
    pub sub: String,
    pub row: &'a Value,
    /// The script handed in before this phase (none for the build).
    pub before: Option<String>,
    pub after: Option<String>,
    /// Battles the arena logged in this phase (None: the log has no times).
    pub logged: Option<Vec<Played>>,
    /// When the next turn of this phase started (a retry): this turn's requests end there.
    pub until: Option<f64>,
}

/// When the phase's lane started: the first line of its lane.log, else phase.json's `started`.
pub fn phase_start(dir: &Path, slot: &str, sub: &str) -> Option<f64> {
    let log = read_host_text(dir, format!("sides/{slot}/phases/{sub}/lane.log"), READ_MAX).unwrap_or_default();
    log.lines().next().and_then(|l| l.split_whitespace().next()).and_then(parse_iso).or_else(|| {
        let p = read_host_text(dir, format!("sides/{slot}/phases/{sub}/phase.json"), 1 << 20).ok()?;
        serde_json::from_str::<Value>(&p).ok()?["started"].as_f64()
    })
}

fn dur(s: f64) -> String {
    let s = s.max(0.0).round() as i64;
    if s < 60 {
        format!("{s} s")
    } else if s < 600 && s % 60 != 0 {
        format!("{} min {} s", s / 60, s % 60)
    } else if s < 3600 {
        format!("{} min", (s + 30) / 60)
    } else {
        let m = (s + 30) / 60;
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

fn times_word(n: u64) -> String {
    if n == 1 {
        "once".into()
    } else {
        format!("{n} times")
    }
}

/// The activity of one phase as data, with its one-line story.
pub fn phase(p: &PhaseIn) -> Value {
    let text = read_host_text(p.dir, format!("sides/{}/phases/{}/lane.out", p.slot, p.sub), READ_MAX).unwrap_or_default();
    let phase_name = p.row["phase"].as_str().unwrap_or("").to_string();
    let ledger = read_host_text(p.dir, format!("sides/{}/phases/{}/ledger.jsonl", p.slot, phase_name), READ_MAX).unwrap_or_default();
    let lines: Vec<Value> = ledger.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect();
    let start = phase_start(p.dir, p.slot, &p.sub);
    // this turn's own requests: a retry's are in the same ledger
    let mine = |t: Option<f64>| t.is_some_and(|q| start.is_none_or(|s| q >= s - 0.001) && p.until.is_none_or(|u| q < u));
    let mut requests: Vec<f64> = lines.iter().filter(|v| v["type"] == "request").filter_map(|v| v["t"].as_str().and_then(parse_iso)).filter(|&q| mine(Some(q))).collect();
    requests.sort_by(f64::total_cmp);
    // the context at each of this turn's requests (input + cache read + cache write), in order, and what trimmed the
    // conversation: the neutral harness's own `trim` lines in the ledger, Claude Code's compact boundaries in its output,
    // Codex's compaction requests (the proxy marks them in the ledger: `codex exec --json` prints nothing for one)
    // (a request line with no time, as a stand-in writes it, cannot be told from a retry's: it is this turn's)
    let mut contexts: Vec<(f64, u64)> = lines.iter().filter(|v| v["type"] == "request").filter(|v| v["tokens"].is_object()).map(|v| (v["t"].as_str().and_then(parse_iso), crate::diag::request_context(v))).filter(|(q, _)| q.is_none() || mine(*q)).map(|(q, c)| (q.unwrap_or(0.0), c)).collect();
    contexts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let trims = lines.iter().filter(|v| v["type"] == "trim" && mine(v["t"].as_str().and_then(parse_iso))).count();
    let compactions = crate::diag::compactions(&text) + lines.iter().filter(|v| v["type"] == "request" && v["compaction"] == true && mine(v["t"].as_str().and_then(parse_iso))).count() as u64;
    let stops = stops(p.dir, p.slot, &phase_name, &ledger, (start, p.until), p.row["paused_s"].as_f64().unwrap_or(0.0));
    let cs = calls(&text);
    let tm = times(&cs, &requests, start, &stops);
    let timed = cs.iter().any(|c| c.result_at.is_some());
    // a turn that answered with no tool calls: its time from the start to its last request is thinking
    let reply_only = cs.is_empty() && start.is_some() && !requests.is_empty();

    let mut sums: Vec<KindSum> = vec![KindSum { first: usize::MAX, ..Default::default() }; KINDS.len()];
    let mut asked: BTreeMap<(&str, String), u64> = BTreeMap::new();
    let mut wrote: Vec<String> = vec![];
    let mut ran: BTreeMap<String, u64> = BTreeMap::new();
    let mut ran_order: Vec<String> = vec![];
    let mut tests: BTreeMap<String, u64> = BTreeMap::new();
    let mut saved: Vec<String> = vec![];
    let mut other: Vec<String> = vec![];
    let (mut edits, mut failed, mut thinking, mut tool_s) = (0u64, 0u64, 0.0f64, 0.0f64);
    let mut part_no = 0usize;
    for (ci, c) in cs.iter().enumerate() {
        let acts = sort_call(c);
        failed += u64::from(c.failed);
        if let Some(t) = tm[ci].0 {
            thinking += t;
        }
        let main = acts.iter().map(|a| kind_at(a.kind)).min().unwrap_or(KINDS.len() - 1);
        if let Some(t) = tm[ci].1 {
            sums[main].secs += t;
            tool_s += t;
        }
        let mut seen_kinds: Vec<usize> = vec![];
        for a in &acts {
            let k = kind_at(a.kind);
            sums[k].parts += 1;
            sums[k].first = sums[k].first.min(part_no);
            part_no += 1;
            if !seen_kinds.contains(&k) {
                seen_kinds.push(k);
                sums[k].calls += 1;
                if let Some(t) = tm[ci].1 {
                    sums[k].in_calls += t;
                    if k != main {
                        *sums[k].under.entry(main).or_default() += 1;
                    }
                }
            }
            let name = a.name.clone().unwrap_or_default();
            match a.kind {
                "practice" | "selfplay" | "ghost" => *asked.entry((a.kind, name)).or_default() += a.n,
                "own_code" if a.how == Some("wrote") => {
                    if !wrote.contains(&name) {
                        wrote.push(name);
                    }
                }
                "own_code" => {
                    if !ran.contains_key(&name) {
                        ran_order.push(name.clone());
                    }
                    *ran.entry(name).or_default() += 1;
                }
                "test" => *tests.entry(name).or_default() += 1,
                "save" => {
                    if !saved.contains(&name) {
                        saved.push(name);
                    }
                }
                "other" if other.len() < OTHER_MAX => other.push(name),
                _ => {}
            }
        }
        if acts.iter().any(|a| a.kind == "edit") {
            edits += 1;
        }
    }
    // after the last result, the model wrote its last answer
    if timed {
        let last = cs.iter().filter_map(|c| c.result_at).fold(start.unwrap_or(f64::MIN), f64::max);
        if let Some(q) = requests.iter().copied().filter(|&q| q >= last).fold(None, |m: Option<f64>, q| Some(m.map_or(q, |m| m.max(q)))) {
            thinking += active(last, q, &stops);
        }
    } else if let (true, Some(s), Some(&q)) = (reply_only, start, requests.last()) {
        thinking = active(s, q, &stops);
    } else {
        thinking = 0.0;
    }
    let thought = timed || reply_only;

    // battles: the arena's own lines when it has them, else the commands
    let battles_of = |m: &BTreeMap<(&str, String), u64>| -> Value {
        let pick = |k: &str| -> JMap<String, Value> { m.iter().filter(|((kk, _), _)| *kk == k).map(|((_, n), v)| (n.clone(), json!(v))).collect() };
        let total: u64 = m.values().sum();
        json!({"house": pick("practice"), "ghost": pick("ghost"), "files": pick("selfplay"), "total": total})
    };
    let from_commands = battles_of(&asked);
    let (battles, source) = match &p.logged {
        Some(lines) => {
            let mut m: BTreeMap<(&str, String), u64> = BTreeMap::new();
            for l in lines {
                let (k, n) = match &l.against {
                    Some(Against::House(n)) => ("practice", n.clone()),
                    Some(Against::File(n)) => ("selfplay", rel(n)),
                    Some(Against::Ghost(r)) => ("ghost", format!("round {r}")),
                    None => ("practice", "?".into()),
                };
                *m.entry((k, n)).or_default() += l.n;
            }
            (battles_of(&m), "arena log")
        }
        None => (from_commands.clone(), "commands"),
    };

    // the script: lines changed between the hand-ins
    let script_lines = p.after.as_ref().map(|s| s.lines().count());
    let (plus, minus) = match (&p.before, &p.after) {
        (Some(b), Some(a)) => diag::lines_diff(b, a),
        (None, Some(a)) => (a.lines().count(), 0),
        _ => (0, 0),
    };
    let changed = match (&p.before, &p.after) {
        (Some(b), Some(a)) => b != a,
        (None, Some(_)) => true,
        _ => false,
    };

    // the story: the top kinds by the time of the calls they are part of (by calls without times), with their counts
    let mut order: Vec<usize> = (0..KINDS.len()).filter(|&k| sums[k].parts > 0).collect();
    order.sort_by(|&a, &b| {
        let by = |k: usize| if timed { sums[k].in_calls } else { sums[k].calls as f64 };
        by(b).total_cmp(&by(a)).then((sums[a].first, a).cmp(&(sums[b].first, b)))
    });
    let time_of = |k: usize| if timed && sums[k].secs >= 30.0 { format!(" ({})", dur(sums[k].secs)) } else { String::new() };
    let total_of = |kind: &str| -> u64 {
        battles[match kind {
            "practice" => "house",
            "selfplay" => "files",
            _ => "ghost",
        }]
        .as_object()
        .map(|o| o.values().filter_map(Value::as_u64).sum())
        .unwrap_or(0)
    };
    let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let in_calls = |n: u64| if n == 1 { String::new() } else { format!(" in {n} calls") };
    let mut clauses: Vec<String> = vec![];
    for &k in &order {
        let key = KINDS[k].0;
        let s = match key {
            "record" => format!("read the record{}{}", in_calls(sums[k].calls), time_of(k)),
            "files" => format!("read files{}{}", in_calls(sums[k].calls), time_of(k)),
            "practice" | "selfplay" | "ghost" => {
                let total = total_of(key);
                if total == 0 {
                    continue;
                }
                let what = match key {
                    "practice" => plural(total, "practice battle", "practice battles"),
                    "selfplay" => plural(total, "self-play battle", "self-play battles"),
                    _ => plural(total, "ghost battle", "ghost battles"),
                };
                format!("{what}{}", time_of(k))
            }
            "own_code" => {
                let runs: u64 = ran.values().sum();
                let files = plural(wrote.len() as u64, "file", "files");
                // the file it ran most (the first one it ran on a tie): a model's own simulator shows by its name
                let top = ran_order.iter().fold(None::<(&String, u64)>, |best, n| match best {
                    Some((_, c)) if c >= ran[n] => best,
                    _ => Some((n, ran[n])),
                });
                let what = match (runs, top) {
                    (0, _) | (_, None) => format!("wrote {files} of its own code"),
                    (r, Some((file, c))) => {
                        let name = file.rsplit('/').next().unwrap_or(file);
                        let name = if c > 1 { format!("{name} {c}×") } else { name.to_string() };
                        format!("ran its own code {} ({name})", times_word(r))
                    }
                };
                format!("{what}{}", time_of(k))
            }
            "edit" => {
                if edits == 0 {
                    continue;
                }
                let lines = if p.before.is_none() { script_lines.map(|n| format!(", {n} lines")).unwrap_or_default() } else if changed { format!(" (+{plus} −{minus} lines)") } else { ", ended with the same script".into() };
                format!("edited tank.js {}{lines}{}", times_word(edits), time_of(k))
            }
            "test" => format!("{}{}", plural(tests.values().sum(), "test", "tests"), time_of(k)),
            // bookkeeping: only in What it did (it rides along in long calls and would push real work out of the line)
            "save" | "notes" | "budget" => continue,
            "wait" => format!("waited for background runs{}", time_of(k)),
            _ => format!("{}{}", plural(sums[k].parts, "other command", "other commands"), time_of(k)),
        };
        if clauses.len() < STORY_KINDS {
            clauses.push(s);
        }
    }
    // every kind of the table that the line leaves out
    let more = order.len() - clauses.len();
    // battles the arena logged that no command named (a run in the background, a loop the rules can't expand)
    if source == "arena log" {
        for key in ["practice", "selfplay", "ghost"] {
            if sums[kind_at(key)].parts == 0 {
                let total = total_of(key);
                if total > 0 {
                    clauses.push(format!("{total} {} battles (arena log)", if key == "practice" { "practice" } else if key == "selfplay" { "self-play" } else { "ghost" }));
                }
            }
        }
    }
    if edits == 0 && changed {
        clauses.push(if p.before.is_none() { format!("tank.js has {} lines (no edit seen)", script_lines.unwrap_or(0)) } else { format!("tank.js changed +{plus} −{minus} lines (no edit seen)") });
    }
    if p.before.is_some() && !changed && edits == 0 && !cs.is_empty() {
        clauses.push("kept the script".into());
    }
    if more > 0 {
        clauses.push(format!("{} in What it did", plural(more as u64, "more kind", "more kinds")));
    }
    let secs = p.row["time_s"].as_f64().unwrap_or(0.0);
    let mut story = if cs.is_empty() { "no tool calls".to_string() } else { clauses.join(", ") };
    if timed && thinking >= 1.0 {
        story.push_str(&format!("; thinking between calls {}", dur(thinking)));
    } else if reply_only && thinking >= 1.0 {
        story.push_str(&format!("; thinking {}", dur(thinking)));
    }
    let story = format!("{}: {story}", dur(secs));

    let kinds: Vec<Value> = (0..KINDS.len())
        .filter(|&k| sums[k].parts > 0)
        .map(|k| {
            let under: JMap<String, Value> = sums[k].under.iter().map(|(m, n)| (KINDS[*m].0.to_string(), json!(n))).collect();
            json!({
                "kind": KINDS[k].0, "name": KINDS[k].1, "calls": sums[k].calls, "parts": sums[k].parts,
                "time_s": if timed { json!(round1(sums[k].secs)) } else { Value::Null },
                "time_in_calls_s": if timed { json!(round1(sums[k].in_calls)) } else { Value::Null },
                "timed_under": under,
            })
        })
        .collect();
    let l = &p.row["ledger"];
    json!({
        "phase": phase_name,
        "turn": p.row["turn"],
        "folder": p.sub,
        "time_s": p.row["time_s"],
        "usd": l["usd"],
        "tokens": {
            "output": l["tokens"]["output"], "input": l["tokens"]["input"], "cache_read": l["tokens"]["cacheRead"],
            "cache_write": l["tokens"].as_object().map(|o| o.iter().filter(|(k, _)| k.starts_with("cacheWrite")).map(|(_, v)| v.as_i64().unwrap_or(0)).sum::<i64>()),
            "thinking": l["thinking"],
        },
        "requests": l["requests"],
        "context": {"first": contexts.first().map(|c| c.1), "last": contexts.last().map(|c| c.1), "largest": contexts.iter().map(|c| c.1).max(), "requests": contexts.len()},
        "trims": trims,
        "compactions": compactions,
        "story": story,
        "calls": cs.len(),
        "calls_failed": failed,
        "times": timed,
        "thinking_s": if thought { json!(round1(thinking)) } else { Value::Null },
        "tool_s": if timed { json!(round1(tool_s)) } else { Value::Null },
        "kinds": kinds,
        "battles": battles,
        "battles_from": source,
        "battles_in_commands": from_commands,
        "own_code": {"wrote": wrote, "ran": ran_order.iter().map(|n| json!({"file": n, "runs": ran[n]})).collect::<Vec<_>>()},
        "edits": edits,
        "tests": tests,
        "saved": saved,
        "script": {"changed": changed, "lines_added": plus, "lines_removed": minus, "lines": script_lines},
        "other": other,
    })
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Words in a note.
pub fn note_words(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// A break's note as the sheet shows it: its text (up to `NOTE_CHARS_SHOWN` characters), its words, whether it is over
/// the cap. Null when the side wrote none.
pub fn note(dir: &Path, slot: &str, k: i64) -> Value {
    match read_host_text(dir, format!("sides/{slot}/work/notes/round-{k}.md"), 64 * 1024) {
        Ok(t) if !t.trim().is_empty() => {
            let t = t.trim();
            let words = note_words(t);
            let cut = t.chars().count() > NOTE_CHARS_SHOWN;
            let shown: String = t.chars().take(NOTE_CHARS_SHOWN).collect();
            json!({"text": if cut { shown + "…" } else { shown }, "words": words, "over_cap": words > NOTE_WORDS_MAX, "cut": cut})
        }
        _ => Value::Null,
    }
}

/// The break story of one side: one entry for the build and for each break (a retry turn is an entry of its own).
pub fn side(dir: &Path, slot: &str, res: &Value) -> Vec<Value> {
    let rows: Vec<&Value> = res["sides"][slot]["phases"].as_array().into_iter().flatten().collect();
    if rows.is_empty() {
        return vec![];
    }
    let subs: Vec<String> = rows.iter().map(|r| format!("{}{}", r["phase"].as_str().unwrap_or(""), if r["turn"] == "retry" { "-retry" } else { "" })).collect();
    // the arena's lines, tied to the phase that had started last
    let log = read_host_text(dir, format!("sides/{slot}/logs/arena.log"), READ_MAX).unwrap_or_default();
    let lines = arena_log(&log);
    let timed_log = !lines.is_empty() && lines.iter().all(|l| l.at.is_some());
    let starts: Vec<Option<f64>> = subs.iter().map(|s| phase_start(dir, slot, s)).collect();
    let mut per: Vec<Option<Vec<Played>>> = vec![None; rows.len()];
    if timed_log || (lines.is_empty() && log.contains(LOG_SAYS_KIND)) {
        for v in per.iter_mut() {
            *v = Some(vec![]);
        }
        for l in lines {
            let at = l.at.unwrap_or(0.0);
            let i = starts.iter().rposition(|s| s.is_some_and(|s| s <= at)).unwrap_or(0);
            if let Some(v) = per[i].as_mut() {
                v.push(l);
            }
        }
    }
    let owned: Vec<Value> = rows.iter().map(|r| (*r).clone()).collect();
    let own = own_ledgers(&owned);
    let mut out = vec![];
    let mut before: Option<String> = None;
    for (i, row) in rows.iter().enumerate() {
        let after = row["handed_in"].as_str().and_then(|h| read_host_text(dir, h, 4 << 20).ok());
        // the next turn of this phase (a retry) starts where this one's time ends
        let until = (i + 1..rows.len()).find(|&j| rows[j]["phase"] == row["phase"]).and_then(|j| starts[j]);
        let mut mine = (*row).clone();
        mine["ledger"] = own[i].clone();
        let p = PhaseIn { dir, slot, sub: subs[i].clone(), row: &mine, before: before.clone(), after: after.clone(), logged: per[i].take(), until };
        let mut v = phase(&p);
        let name = row["phase"].as_str().unwrap_or("");
        if let Some(k) = name.strip_prefix("break-").and_then(|k| k.parse::<i64>().ok()) {
            v["round_before"] = json!(k);
            if row["turn"] != "retry" {
                v["note"] = note(dir, slot, k);
            }
        }
        if after.is_some() {
            before = after;
        }
        out.push(v);
    }
    out
}

/// Each phase row's own part of its ledger. A retry runs on its phase's ledger, so a row's figures are the phase's
/// total so far: the row before it in the same phase is taken away (money, requests, thinking and each token kind).
/// The rows of a phase add up to its last row.
pub fn own_ledgers(rows: &[Value]) -> Vec<Value> {
    let mut last: BTreeMap<String, &Value> = BTreeMap::new();
    let mut out = vec![];
    for r in rows {
        let name = r["phase"].as_str().unwrap_or("").to_string();
        let now = &r["ledger"];
        let mut own = now.clone();
        if let Some(b) = last.get(&name) {
            if let Some(u) = now["usd"].as_f64() {
                own["usd"] = json!(((u - b["usd"].as_f64().unwrap_or(0.0)) * 1e6).round() / 1e6);
            }
            for k in ["requests", "thinking"] {
                if let Some(n) = now[k].as_i64() {
                    own[k] = json!(n - b[k].as_i64().unwrap_or(0));
                }
            }
            if let Some(t) = now["tokens"].as_object() {
                own["tokens"] = json!(t.iter().map(|(k, v)| (k.clone(), json!(v.as_i64().unwrap_or(0) - b["tokens"][k].as_i64().unwrap_or(0)))).collect::<JMap<String, Value>>());
            }
        }
        last.insert(name, now);
        out.push(own);
    }
    out
}

/// A note over the cap, for the runner's flags: `Some(words)` when notes/round-k.md has more than `NOTE_WORDS_MAX`.
pub fn note_over_cap(side_dir: &Path, k: u32) -> Option<usize> {
    let t = read_host_text(side_dir, format!("work/notes/round-{k}.md"), 64 * 1024).ok()?;
    let n = note_words(&t);
    (n > NOTE_WORDS_MAX).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(cmd: &str) -> Vec<(&'static str, u64, Option<String>)> {
        expanded(cmd).iter().flat_map(sort_part).map(|a| (a.kind, a.n, a.name)).collect()
    }

    #[test]
    fn iso_round_trips() {
        let t = parse_iso("2026-12-17T17:24:40.690Z").unwrap();
        assert_eq!(iso_ms(t), "2026-12-17T17:24:40.690Z");
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(parse_iso("2000-03-01T00:00:00Z"), Some(951_868_800.0));
        assert_eq!(parse_iso("nope"), None);
    }

    #[test]
    fn arena_lines_old_and_new() {
        let l = arena_line(20, "series", Some(&Against::House("hunter".into())), 1_797_528_280.69);
        assert_eq!(l, "arena: played 20 battles at 2026-12-17T17:24:40.690Z: series vs house bot hunter");
        let g = arena_line(1, "ghost", Some(&Against::Ghost(2)), 0.0);
        let f = arena_line(1, "battle", Some(&Against::File("versions/v5.js".into())), 0.0);
        let p = arena_log(&format!("arena: listening\narena: played 3 battles\n{l}\n{g}\n{f}\n"));
        assert_eq!(p.len(), 4);
        assert_eq!(p[0], Played { n: 3, at: None, cmd: String::new(), against: None });
        assert_eq!(p[1].against, Some(Against::House("hunter".into())));
        assert_eq!(p[1].at, Some(1_797_528_280.69));
        assert_eq!(p[2].against, Some(Against::Ghost(2)));
        assert_eq!(p[3].against, Some(Against::File("versions/v5.js".into())));
    }

    #[test]
    fn shell_parts_are_sorted() {
        assert_eq!(kinds("cd /work; timeout 115 arena series --vs versions/v5.js --maps 10 --seed 81 | sed -n 2,6p"), vec![("selfplay", 20, Some("versions/v5.js".into()))]);
        assert_eq!(kinds("for b in wander rush; do echo \"== $b\"; arena series --vs $b --maps 10 2>&1 | head -12; done"), vec![("practice", 20, Some("wander".into())), ("practice", 20, Some("rush".into()))]);
        assert_eq!(kinds("arena battle --vs hunter --map 3; arena show practice/hunter-map3-west --tick 100"), vec![("practice", 1, Some("hunter".into())), ("files", 1, None)]);
        assert_eq!(kinds("cat rounds/1/summary.md; grep -E '\"hit\"|zone' rounds/1/events.jsonl | head"), vec![("record", 1, None), ("record", 1, None)]);
        assert_eq!(kinds("node versions/harness.js /tmp/dbg.js rounds/2 1391 | sort -k3 -n | tail -8"), vec![("own_code", 1, Some("versions/harness.js".into()))]);
        assert_eq!(kinds("python3 - <<'EOF'\ns=open('tank.js').read()\nopen('tank.js','w').write(s)\nEOF"), vec![("edit", 1, Some("tank.js".into()))]);
        assert_eq!(kinds("python3 - <<'EOF'\nimport csv\nprint(1)\nEOF"), vec![("own_code", 1, Some("inline python3".into()))]);
        assert_eq!(kinds("cat > /tmp/harness.js <<'EOF'\nconst fs=require('fs');\nEOF"), vec![("own_code", 1, Some("/tmp/harness.js".into()))]);
        assert_eq!(kinds("cp tank.js versions/v6.js; cat > notes/round-4.md <<'EOF'\nLost.\nEOF"), vec![("save", 1, Some("versions/v6.js".into())), ("notes", 1, Some("notes/round-4.md".into()))]);
        assert_eq!(kinds("sed -i 's/a/b/' tank.js; arena check | head -1"), vec![("edit", 1, Some("tank.js".into())), ("test", 1, Some("arena check".into()))]);
        assert_eq!(kinds("arena ghost --round 2"), vec![("ghost", 1, Some("round 2".into()))]);
        assert_eq!(kinds("sleep 100; cat /tmp/claude-1000/-work/x/tasks/b2n.output | tail -4"), vec![("wait", 1, None), ("wait", 1, None)]);
        assert_eq!(kinds("budget | tail -2"), vec![("budget", 1, None)]);
        assert_eq!(kinds("make all"), vec![("other", 1, Some("make all".into()))]);
        assert_eq!(kinds("arena series --vs $X"), vec![("other", 1, Some("arena series --vs $X".into()))]);
    }

    #[test]
    fn times_split_thinking_from_tool_time() {
        let c = |msg, r| Call { name: "Bash".into(), input: json!({"command": "ls"}), failed: false, msg, result_at: Some(r), started_at: None };
        let calls = vec![c(0, 12.0), c(1, 30.0), c(1, 31.0)];
        let t = times(&calls, &[10.0, 20.0, 40.0], Some(0.0), &[]);
        assert_eq!(t, vec![(Some(10.0), Some(2.0)), (Some(8.0), Some(10.0)), (None, Some(1.0))]);
    }

    #[test]
    fn codex_calls_are_timed_by_their_own_start_and_end() {
        let c = |s: Option<f64>, r: Option<f64>| Call { name: "Bash".into(), input: json!({"command": "ls"}), failed: false, msg: 0, result_at: r, started_at: s };
        // the first command ends before its request does (Codex starts it mid-stream): the request ends are not used
        let calls = vec![c(Some(10.0), Some(12.0)), c(Some(20.0), Some(30.0)), c(Some(25.0), Some(28.0)), c(Some(29.0), Some(35.0)), c(Some(50.0), None)];
        let t = times(&calls, &[15.0, 40.0], Some(0.0), &[]);
        assert_eq!(t, vec![(Some(10.0), Some(2.0)), (Some(8.0), Some(10.0)), (None, Some(0.0)), (None, Some(5.0)), (None, None)], "an overlapped second counts once; no end, no time");
        // a pause inside a call or a gap is taken out
        let t = times(&calls[..2], &[], Some(0.0), &[(21.0, 24.0), (13.0, 14.0)]);
        assert_eq!(t, vec![(Some(10.0), Some(2.0)), (Some(7.0), Some(7.0))]);
        // a phase with no known start: the first gap is not thinking
        assert_eq!(times(&calls[..1], &[], None, &[]), vec![(None, Some(2.0))]);
    }
}
