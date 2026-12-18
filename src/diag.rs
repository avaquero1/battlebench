//! The diagnostics of design 5.7 that are counted from a match folder, one side at a time. They are shown beside the
//! rating and never go into it.
//!
//! - **Grounded**, from the side's tool log (each turn's `lane.out`): in each break, did the model read the round's
//!   record before its first edit of `tank.js`, and in each phase, did it battle after its last edit?
//! - **Running**, from the rounds' `orders.csv`: errors, soft stops (out of ops) and restarts (the hard stop), per battle and per round (a round is
//!   several battles), and the median and the largest ops a tick.
//! - **Size**: lines in each script version that played, lines changed in each break (between the scripts of round k
//!   and round k + 1), and the context size in each phase (the largest request in its ledger).
//!
//! The tool log is read as JSON lines: Claude Code's stream-json (assistant messages with `tool_use` blocks, each
//! result in a later user message), or a lane's plain log of one `{"type":"tool_use","name","input"}` line per call
//! (lanes/README.md). A shell command is split at `&&`, `||`, `;`, `|` and new lines, and each part is read on its own:
//! it reads round K's record when it names `rounds/K` (or `rounds/*`) or is an `arena` command with `--round K`; it
//! battles when it runs `arena battle`, `arena series` or `arena ghost`; it edits `tank.js` by a redirection, `cp`,
//! `mv`, `tee`, `sed -i`, or code that writes a file named tank.js. An edit tool (Edit, Write, ...) edits when its path
//! is `tank.js` and its result was not an error. When the script changed in a phase but no edit was seen, the phase is
//! counted as `unseen`, not as grounded or ungrounded.

use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

use crate::hostfile::{read_host_json, read_host_text, READ_MAX};

/// One part of a tool call, as far as Grounded needs it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// The rounds whose record it reads; `all` for `rounds/*`.
    pub reads: Vec<u32>,
    pub reads_all: bool,
    pub edits: bool,
    pub battles: bool,
}

impl Step {
    fn reads_round(&self, k: u32) -> bool {
        self.reads_all || self.reads.contains(&k)
    }
}

/// The tool calls in a lane's output, in order: (tool name, input, whether its result was an error).
pub fn calls(text: &str) -> Vec<(String, Value, bool)> {
    let mut uses: Vec<(Option<String>, String, Value)> = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut plain_failed: Vec<bool> = vec![];
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("tool_use") => {
                uses.push((None, v["name"].as_str().unwrap_or("").to_string(), v["input"].clone()));
                plain_failed.push(v["is_error"].as_bool() == Some(true));
            }
            Some("assistant") => {
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                    let id = b["id"].as_str().map(String::from);
                    if let Some(i) = &id {
                        if !seen.insert(i.clone()) {
                            continue;
                        }
                    }
                    uses.push((id, b["name"].as_str().unwrap_or("").to_string(), b["input"].clone()));
                    plain_failed.push(false);
                }
            }
            Some("user") => {
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result" && b["is_error"] == true) {
                    if let Some(i) = b["tool_use_id"].as_str() {
                        failed.insert(i.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    uses.into_iter()
        .zip(plain_failed)
        .map(|((id, name, input), pf)| {
            let err = pf || id.is_some_and(|i| failed.contains(&i));
            (name, input, err)
        })
        .collect()
}

/// The steps of one tool call.
pub fn steps(name: &str, input: &Value, failed: bool) -> Vec<Step> {
    let command = match &input["command"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    };
    if let Some(c) = command {
        return shell(&c);
    }
    let paths: Vec<&str> = ["file_path", "path", "notebook_path", "pattern", "glob"].iter().filter_map(|k| input[*k].as_str()).collect();
    let edit_tool = matches!(name.to_ascii_lowercase().as_str(), "edit" | "write" | "multiedit" | "notebookedit" | "str_replace_editor" | "write_file" | "edit_file");
    let mut s = Step::default();
    if edit_tool {
        s.edits = !failed && input["file_path"].as_str().or(input["path"].as_str()).is_some_and(is_script);
    } else {
        for p in paths {
            mentions(p, &mut s);
        }
    }
    if s == Step::default() {
        vec![]
    } else {
        vec![s]
    }
}

/// `tank.js` in the workspace (not the example's or a practice copy).
pub(crate) fn is_script(p: &str) -> bool {
    let p = p.trim_matches(|c| c == '"' || c == '\'' || c == ';' || c == ')');
    let p = p.strip_prefix("/work/").or(p.strip_prefix("./")).unwrap_or(p);
    p == "tank.js"
}

/// The rounds whose record a text names: `rounds/K`, `rounds/*`, `rounds/{...}`.
fn mentions(text: &str, s: &mut Step) {
    let mut rest = text;
    while let Some(i) = rest.find("rounds/") {
        let after = &rest[i + 7..];
        let before_ok = i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric();
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if before_ok {
            if let Ok(k) = digits.parse::<u32>() {
                s.reads.push(k);
            } else if after.starts_with('*') || after.starts_with('{') || after.starts_with('[') {
                s.reads_all = true;
            }
        }
        rest = after;
    }
}

/// A shell command's steps, one per part. A here-document's body is read as part of the line that opens it.
fn shell(cmd: &str) -> Vec<Step> {
    let mut out = vec![];
    let lines: Vec<&str> = cmd.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let mut body = String::new();
        if let Some(d) = heredoc(line) {
            while i < lines.len() && lines[i].trim() != d {
                body.push_str(lines[i]);
                body.push('\n');
                i += 1;
            }
            i += 1;
        }
        let parts = split_ops(line);
        let n = parts.len();
        for (j, part) in parts.into_iter().enumerate() {
            let s = part_step(part, if j + 1 == n { &body } else { "" });
            if s != Step::default() {
                out.push(s);
            }
        }
    }
    out
}

fn heredoc(line: &str) -> Option<String> {
    let i = line.find("<<")?;
    let rest = line[i + 2..].trim_start_matches('-').trim_start();
    if rest.starts_with('<') {
        return None; // a here-string
    }
    let d: String = rest.trim_start_matches(['\'', '"']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    (!d.is_empty()).then_some(d)
}

fn split_ops(line: &str) -> Vec<&str> {
    let mut parts = vec![];
    let b = line.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        let two = &b[i..(i + 2).min(b.len())];
        let cut = if two == b"&&" || two == b"||" {
            2
        } else if b[i] == b';' || (b[i] == b'|' && (i == 0 || b[i - 1] != b'>')) {
            1
        } else {
            0
        };
        if cut > 0 {
            parts.push(&line[start..i]);
            i += cut;
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&line[start..]);
    parts.into_iter().map(str::trim).filter(|p| !p.is_empty()).collect()
}

fn base(t: &str) -> &str {
    t.rsplit('/').next().unwrap_or(t)
}

pub(crate) fn part_step(part: &str, body: &str) -> Step {
    let mut s = Step::default();
    let words: Vec<&str> = part.split_whitespace().collect();
    // the command word, after variable settings and wrappers
    let cmd_at = words.iter().position(|w| !w.contains('=') && !matches!(*w, "sudo" | "env" | "command" | "time" | "nice" | "timeout" | "then" | "do" | "(" | "{")).unwrap_or(0);
    let cmd = words.get(cmd_at).map(|w| base(w)).unwrap_or("");
    let args = &words[(cmd_at + 1).min(words.len())..];
    // reads
    if !matches!(cmd, "ls" | "mkdir" | "cd" | "rm" | "touch") {
        mentions(part, &mut s);
        if cmd == "arena" {
            if let Some(k) = args.windows(2).find(|w| w[0] == "--round").and_then(|w| w[1].parse::<u32>().ok()) {
                s.reads.push(k);
            }
        }
    }
    // battles
    if cmd == "arena" && args.first().is_some_and(|a| matches!(*a, "battle" | "series" | "ghost")) {
        s.battles = true;
    }
    // edits: a redirection into tank.js
    let mut rest = part;
    while let Some(i) = rest.find('>') {
        let after = rest[i + 1..].trim_start_matches(['>', '|']).trim_start();
        let target = after.split_whitespace().next().unwrap_or("");
        if is_script(target) {
            s.edits = true;
        }
        rest = &rest[i + 1..];
    }
    let names_script = args.iter().any(|a| is_script(a));
    match cmd {
        "cp" | "mv" | "install" | "ln" if args.last().is_some_and(|a| is_script(a)) => s.edits = true,
        "tee" if names_script => s.edits = true,
        "sed" | "perl" | "ruby" if names_script && args.iter().any(|a| a.starts_with("-i") || a.starts_with("-pi")) => s.edits = true,
        "patch" | "truncate" if names_script => s.edits = true,
        _ => {}
    }
    // code that writes a file named tank.js (node -e, python -c, or a here-document's body)
    let code = format!("{part}\n{body}");
    if code.contains("tank.js") && ["writeFile", "write_text", "appendFile", ".write("].iter().any(|m| code.contains(m)) {
        s.edits = true;
    }
    s.reads.sort_unstable();
    s.reads.dedup();
    s
}

/// Grounded for one phase: `round` is the record the phase follows (k for break-k, none for the build).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseGround {
    pub phase: String,
    /// A tool call was logged in the phase.
    pub logged: bool,
    pub edited: bool,
    /// Read the round's record before the first edit (breaks with an edit only).
    pub read_first: Option<bool>,
    /// Battled after the last edit (phases with an edit only).
    pub tested: Option<bool>,
}

pub fn ground(phase: &str, round: Option<u32>, steps: &[Step]) -> PhaseGround {
    let first = steps.iter().position(|s| s.edits);
    let last = steps.iter().rposition(|s| s.edits);
    PhaseGround {
        phase: phase.to_string(),
        logged: false,
        edited: first.is_some(),
        read_first: match (round, first) {
            (Some(k), Some(f)) => Some(steps[..=f].iter().any(|s| s.reads_round(k))),
            _ => None,
        },
        tested: last.map(|l| steps[l + 1..].iter().any(|s| s.battles)),
    }
}

/// Lines added and lines removed from `a` to `b` (a longest common subsequence of lines after the common start and
/// end; past 25 M cells, the multiset difference, which can only count fewer).
pub fn lines_diff(a: &str, b: &str) -> (usize, usize) {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    if a.is_empty() || b.is_empty() {
        return (b.len(), a.len());
    }
    if a.len() * b.len() > 25_000_000 {
        let mut m: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
        for x in a {
            *m.entry(x).or_default() += 1;
        }
        for y in b {
            *m.entry(y).or_default() -= 1;
        }
        let removed: i64 = m.values().filter(|v| **v > 0).sum();
        let added: i64 = -m.values().filter(|v| **v < 0).sum::<i64>();
        return (added as usize, removed as usize);
    }
    let mut prev = vec![0u32; b.len() + 1];
    let mut cur = vec![0u32; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y { prev[j] + 1 } else { prev[j + 1].max(cur[j]) };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let common = prev[b.len()] as usize;
    (b.len() - common, a.len() - common)
}

/// Lines added plus lines removed between two texts.
pub fn lines_changed(a: &str, b: &str) -> u32 {
    let (added, removed) = lines_diff(a, b);
    (added + removed) as u32
}

/// One side's Running: from each round's orders.csv, its tank's rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Running {
    /// Rounds played, and the battles in them (a round is three battles in bb1; an old record's round is one).
    pub rounds: u32,
    pub battles: u32,
    pub errors: u64,
    pub soft_stops: u64,
    pub restarts: u64,
    /// Battles in which the script died (100 restarts), and the rounds with at least one such battle.
    pub dead_battles: u32,
    pub dead_rounds: u32,
    /// Ops of every tick the script ran (not its dead ticks).
    pub ops: Vec<u64>,
}

impl Running {
    pub fn add(&mut self, o: &Running) {
        self.rounds += o.rounds;
        self.battles += o.battles;
        self.errors += o.errors;
        self.soft_stops += o.soft_stops;
        self.restarts += o.restarts;
        self.dead_battles += o.dead_battles;
        self.dead_rounds += o.dead_rounds;
        self.ops.extend_from_slice(&o.ops);
    }

    /// (median, largest) ops a tick.
    pub fn ops_median_max(&self) -> Option<(u64, u64)> {
        let mut v = self.ops.clone();
        if v.is_empty() {
            return None;
        }
        v.sort_unstable();
        Some((v[v.len() / 2], v[v.len() - 1]))
    }
}

/// One battle's Running (`battles` is 1, `rounds` is left to the caller: a battle is not a round).
pub fn running(orders_csv: &str, tank: &str) -> Running {
    let mut r = Running { battles: 1, ..Default::default() };
    let head: Vec<&str> = orders_csv.lines().next().unwrap_or("").split(',').collect();
    let col = |n: &str| head.iter().position(|c| *c == n);
    let (ti, oi, ui) = (col("tank"), col("ops"), col("outcome"));
    let (Some(ti), Some(oi), Some(ui)) = (ti, oi, ui) else { return Running::default() };
    let mut dead = false;
    for l in orders_csv.lines().skip(1) {
        let f: Vec<&str> = l.split(',').collect();
        if f.get(ti) != Some(&tank) {
            continue;
        }
        match f.get(ui).copied().unwrap_or("") {
            "error" => r.errors += 1,
            "out-of-ops" => r.soft_stops += 1,
            "restart" => r.restarts += 1,
            "dead" => {
                dead = true;
                continue;
            }
            _ => {}
        }
        r.ops.push(f.get(oi).and_then(|x| x.parse().ok()).unwrap_or(0));
    }
    r.dead_battles = dead as u32;
    r
}

/// The context of one `request` ledger line: the input tokens, cached or not.
pub fn request_context(v: &Value) -> u64 {
    ["input", "cacheRead", "cacheWrite_5m", "cacheWrite_1h"].iter().map(|k| v["tokens"][*k].as_u64().unwrap_or(0)).sum()
}

/// The largest context (input tokens, cached or not) of one request in a ledger.
pub fn context(ledger: &str) -> Option<u64> {
    ledger
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["type"] == "request")
        .map(|v| request_context(&v))
        .max()
}

/// How many times the model's own harness compacted its conversation in a turn, from the turn's output (`lane.out`, one
/// JSON object a line). Only a line whose own type says so counts: a model's tool output that quotes one is inside a
/// string. Claude Code (stream-json): `{"type":"system","subtype":"compact_boundary"}`, which it writes once a compaction
/// is done. Codex (`codex exec --json`): a `context_compacted` event, or a completed item of type `context_compaction`;
/// no Codex run has had one yet, so these names are read from its own program (0.179.0: `ContextCompacted`,
/// `contextCompaction`) and are unchecked against a real stream. The neutral harness never compacts (it trims: the
/// ledger's `trim` lines).
pub fn compactions(lane_out: &str) -> u64 {
    lane_out
        .lines()
        .filter(|l| l.contains("ompact"))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| {
            let ty = v["type"].as_str().unwrap_or("");
            let item = v["item"]["type"].as_str().unwrap_or("");
            (ty == "system" && v["subtype"] == "compact_boundary")
                || matches!(ty, "context_compacted" | "thread.compacted")
                || (ty == "item.completed" && matches!(item, "context_compaction" | "contextCompaction"))
        })
        .count() as u64
}

/// Everything 5.7 counts for one model side of a match.
#[derive(Clone, Debug, Default)]
pub struct Side {
    pub phases: Vec<PhaseGround>,
    /// Phases whose script changed with no edit in the tool log.
    pub unseen: u32,
    /// Lines of each script version that played (a version that played two rounds in a row is one).
    pub lines: Vec<u32>,
    /// Lines changed in break k (between round k's script and round k + 1's), k = 1, 2, ...
    pub changed: Vec<u32>,
    /// The largest context in each phase, in order (build, break-1, ...).
    pub context: Vec<(String, Option<u64>)>,
}

impl Side {
    /// (breaks that read the record before the first edit, breaks with an edit)
    pub fn read_first(&self) -> [u32; 2] {
        let v: Vec<bool> = self.phases.iter().filter_map(|p| p.read_first).collect();
        [v.iter().filter(|x| **x).count() as u32, v.len() as u32]
    }
    /// (phases that battled after the last edit, phases with an edit)
    pub fn tested(&self) -> [u32; 2] {
        let v: Vec<bool> = self.phases.iter().filter_map(|p| p.tested).collect();
        [v.iter().filter(|x| **x).count() as u32, v.len() as u32]
    }
    pub fn logged(&self) -> bool {
        self.phases.iter().any(|p| p.logged)
    }
}

/// The model side `slot` (A or B) of a match folder, with its result.json.
pub fn side(dir: &Path, res: &Value, slot: &str) -> Side {
    let s = &res["sides"][slot];
    let mut out = Side::default();
    // the scripts that played, by round, and the text of each
    let played: Vec<(u32, String, String)> = s["scripts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| Some((x["round"].as_u64()? as u32, x["script"].as_str()?.to_string(), x["sha256"].as_str().unwrap_or("").to_string())))
        .collect();
    // every read is through the host-file rule: a path from result.json that leaves the folder or is a link reads as empty
    let text = |p: &str| read_host_text(dir, p, READ_MAX).unwrap_or_default();
    let mut last_sha = None;
    for (_, p, sha) in &played {
        if last_sha.as_ref() != Some(sha) {
            out.lines.push(text(p).lines().count() as u32);
        }
        last_sha = Some(sha.clone());
    }
    for w in played.windows(2) {
        out.changed.push(if w[0].2 == w[1].2 && !w[0].2.is_empty() { 0 } else { lines_changed(&text(&w[0].1), &text(&w[1].1)) });
    }
    // the phases, in order, each with its turns (main, then retry)
    let mut names: Vec<String> = vec![];
    for p in s["phases"].as_array().into_iter().flatten() {
        if let Some(n) = p["phase"].as_str() {
            if !names.iter().any(|x| x == n) {
                names.push(n.to_string());
            }
        }
    }
    let sha_of = |round: u32| played.iter().find(|x| x.0 == round).map(|x| x.2.clone());
    for name in &names {
        let mut st = vec![];
        let mut logged = false;
        let mut ctx: Option<u64> = None;
        for d in [name.clone(), format!("{name}-retry")] {
            let pd = format!("sides/{slot}/phases/{d}");
            let calls = calls(&text(&format!("{pd}/lane.out")));
            logged |= !calls.is_empty();
            for (n, i, f) in &calls {
                st.extend(steps(n, i, *f));
            }
            if let Some(c) = context(&text(&format!("{pd}/ledger.jsonl"))) {
                ctx = Some(ctx.map_or(c, |x: u64| x.max(c)));
            }
        }
        let round = name.strip_prefix("break-").and_then(|k| k.parse::<u32>().ok());
        let mut g = ground(name, round, &st);
        g.logged = logged;
        // did the script that played change in this phase?
        let changed = match round {
            Some(k) => matches!((sha_of(k), sha_of(k + 1)), (Some(a), Some(b)) if a != b),
            None => true,
        };
        if logged && changed && !g.edited {
            out.unseen += 1;
        }
        out.phases.push(g);
        out.context.push((name.clone(), ctx));
    }
    out
}

/// Running for one side of a match: its tank in every battle of every round played. A round counts once, however many
/// battles it has; a round whose orders can't be read is not counted.
pub fn side_running(dir: &Path, res: &Value, slot: &str) -> Running {
    let mut r = Running::default();
    for round in res["rounds"].as_array().into_iter().flatten() {
        let k = round["round"].as_i64().unwrap_or(0);
        let tank = if round["west"].as_str() == Some(slot) { "west" } else { "east" };
        let mut one = Running::default();
        // every battle of the round
        for rec in crate::viewer::battle_dirs(dir, k).unwrap_or_default() {
            let Ok(csv) = read_host_text(dir, format!("{rec}/orders.csv"), READ_MAX) else { continue };
            one.add(&running(&csv, tank));
        }
        if one.battles > 0 {
            one.rounds = 1;
            one.dead_rounds = (one.dead_battles > 0) as u32;
            r.add(&one);
        }
    }
    r
}

/// Running and (for a model side) the rest, for both sides of a match folder.
pub fn match_sides(dir: &Path) -> Result<[(Running, Option<Side>); 2], String> {
    let res = read_host_json(dir, "result.json").map_err(|e| format!("{}: {e}", dir.display()))?;
    let one = |slot: &str| {
        let house = res["sides"][slot]["spec"]["kind"] == "house";
        (side_running(dir, &res, slot), (!house).then(|| side(dir, &res, slot)))
    };
    Ok([one("A"), one("B")])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(cmd: &str) -> Vec<Step> {
        shell(cmd)
    }

    #[test]
    fn shell_parts_read_edit_and_battle() {
        let s = one("head -1 rounds/2/summary.md && printf '// x\\n' >> tank.js; arena battle --vs hunter --map 3 | tail -2");
        assert_eq!(s.len(), 3, "the tail is no step: {s:?}");
        assert_eq!(s[0].reads, vec![2]);
        assert!(s[1].edits && !s[1].battles);
        assert!(s[2].battles && !s[2].edits);
    }

    #[test]
    fn edits_by_many_means() {
        for c in [
            "cp example/tank.js tank.js",
            "cp /tmp/new.js /work/tank.js",
            "cat > tank.js <<'EOF'\nfunction tick(v) { return {} }\nEOF",
            "sed -i 's/0.6/0.8/' tank.js",
            "echo x | tee -a tank.js",
            "node -e \"require('fs').writeFileSync('tank.js', s)\"",
            "python3 - <<EOF\nopen('tank.js','w').write(s)\nEOF",
            "mv draft.js ./tank.js",
        ] {
            assert!(one(c).iter().any(|s| s.edits), "{c}");
        }
        for c in ["cat tank.js", "cp tank.js backup.js", "arena check", "node --check tank.js", "wc -l tank.js > /tmp/n", "grep -n fire tank.js 2>/dev/null", "cat example/tank.js > /dev/null"] {
            assert!(!one(c).iter().any(|s| s.edits), "{c}");
        }
    }

    #[test]
    fn reads_and_battles() {
        assert!(one("arena ghost --round 3 | head").iter().any(|s| s.battles && s.reads == vec![3]));
        assert!(one("arena map --round 4").iter().any(|s| s.reads == vec![4] && !s.battles));
        assert!(one("cat rounds/*/summary.md").iter().any(|s| s.reads_all));
        assert!(one("ls rounds/1").is_empty());
        assert!(one("arena series --vs rush --maps 5").iter().any(|s| s.battles));
        assert!(!one("arena check").iter().any(|s| s.battles));
        assert!(!one("cat myrounds/1/x").iter().any(|s| !s.reads.is_empty()));
        // edit tools: the path, and a failed edit does not count
        assert!(steps("Edit", &serde_json::json!({"file_path": "/work/tank.js", "old_string": "a", "new_string": "b"}), false)[0].edits);
        assert!(steps("Write", &serde_json::json!({"file_path": "/work/tank.js"}), true).is_empty());
        assert!(steps("Write", &serde_json::json!({"file_path": "/work/example/tank.js"}), false).is_empty());
        assert_eq!(steps("Read", &serde_json::json!({"file_path": "/work/rounds/2/events.jsonl"}), false)[0].reads, vec![2]);
        assert!(steps("Grep", &serde_json::json!({"pattern": "hit", "path": "rounds/1"}), false)[0].reads == vec![1]);
    }

    #[test]
    fn grounded_per_phase() {
        let r = |k| Step { reads: vec![k], ..Default::default() };
        let e = Step { edits: true, ..Default::default() };
        let b = Step { battles: true, ..Default::default() };
        assert_eq!(ground("break-2", Some(2), &[r(2), e.clone(), b.clone()]).read_first, Some(true));
        assert_eq!(ground("break-2", Some(2), &[r(1), e.clone(), b.clone()]).read_first, Some(false), "another round's record");
        assert_eq!(ground("break-2", Some(2), &[e.clone(), r(2), b.clone()]).read_first, Some(false));
        assert_eq!(ground("break-2", Some(2), &[r(2), e.clone(), b.clone(), e.clone()]).tested, Some(false), "battled, then edited again");
        let none = ground("break-1", Some(1), &[r(1), b.clone()]);
        assert_eq!((none.edited, none.read_first, none.tested), (false, None, None));
        assert_eq!(ground("build", None, &[e.clone(), b]).read_first, None);
    }

    #[test]
    fn the_tool_log_of_claude_code_and_of_a_plain_lane() {
        let cc = [
            r#"{"type":"system","subtype":"init"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"/work/tank.js"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"File has not been read yet"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"arena battle --vs still"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"arena battle --vs still"}}]}}"#,
            "not json",
        ]
        .join("\n");
        let c = calls(&cc);
        assert_eq!(c.len(), 2, "{c:?}");
        assert!(c[0].2 && !c[1].2);
        let plain = r#"{"type":"tool_use","name":"Bash","input":{"command":"cp example/tank.js tank.js"}}"#;
        assert_eq!(calls(plain).len(), 1);
    }

    #[test]
    fn lines_changed_counts_added_and_removed() {
        assert_eq!(lines_changed("a\nb\nc\n", "a\nb\nc\n"), 0);
        assert_eq!(lines_changed("a\nb\nc\n", "a\nb\nc\nd\n"), 1);
        assert_eq!(lines_changed("a\nb\nc\n", "a\nx\nc\n"), 2);
        assert_eq!(lines_changed("", "a\nb\n"), 2);
        assert_eq!(lines_changed("a\nb\nc\nd\n", "b\nc\nd\na\n"), 2);
    }

    /// One diff serves the replay page and the report: added and removed are told apart, and two long texts that share
    /// nothing are counted at once (the viewer used to run the full square on them).
    #[test]
    fn the_line_diff_tells_added_from_removed_and_has_a_size_guard() {
        assert_eq!(lines_diff("a\nb\nc\nd\n", "a\nc\nd\ne\nf\n"), (2, 1));
        assert_eq!(lines_diff("", "a\nb"), (2, 0));
        assert_eq!(lines_diff("a\n", "a\n"), (0, 0));
        let old: String = (0..5001).map(|i| format!("old {i}\n")).collect();
        let new: String = (0..5002).map(|i| format!("new {i}\n")).collect();
        assert_eq!(lines_diff(&old, &new), (5002, 5001));
        assert_eq!(crate::viewer::lines_changed(&old, &new), (5002, 5001));
    }

    #[test]
    fn running_counts_outcomes_and_ops() {
        let csv = "tick,tank,drive,body,turret,fire,ops,outcome\n0,west,,,,0,100,ok\n0,east,,,,0,7,ok\n1,west,,,,0,300,error\n2,west,,,,0,100000000,out-of-ops\n3,west,,,,0,150000000,restart\n4,west,,,,0,0,dead\n";
        let r = running(csv, "west");
        assert_eq!((r.battles, r.rounds, r.errors, r.soft_stops, r.restarts, r.dead_battles, r.ops.len()), (1, 0, 1, 1, 1, 1, 4));
        assert_eq!(r.ops_median_max(), Some((100_000_000, 150_000_000)));
        assert_eq!(running(csv, "east").ops, vec![7]);
    }

    #[test]
    fn compactions_are_counted_by_the_lines_own_type() {
        let cc = "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"compact_metadata\":{\"trigger\":\"auto\",\"pre_tokens\":150000}}";
        let quoted = "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"content\":\"{\\\"type\\\":\\\"system\\\",\\\"subtype\\\":\\\"compact_boundary\\\"}\"}]}}";
        let codex = "{\"type\":\"item.completed\",\"item\":{\"id\":\"i1\",\"type\":\"context_compaction\"}}";
        let started = "{\"type\":\"item.started\",\"item\":{\"id\":\"i1\",\"type\":\"context_compaction\"}}";
        let text = format!("{cc}\n{quoted}\n{{\"type\":\"tool_use\",\"name\":\"Bash\"}}\n{codex}\n{started}\n{{\"type\":\"context_compacted\"}}\nnot json compact_boundary\n{{\"type\":\"system\",\"subtype\":\"compact_boundary\"");
        assert_eq!(compactions(&text), 3, "a quoted event, a started item, text that is not JSON and a half line do not count");
        assert_eq!(compactions(""), 0);
    }

    #[test]
    fn context_is_the_largest_request() {
        let l = "{\"type\":\"request\",\"tokens\":{\"input\":10,\"cacheRead\":2000,\"cacheWrite_5m\":5}}\n{\"type\":\"retry\"}\n{\"type\":\"request\",\"tokens\":{\"input\":2000}}\n";
        assert_eq!(context(l), Some(2015));
        assert_eq!(context(""), None);
    }
}
