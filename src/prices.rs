//! Dollars at list price from a lane's ledger (design 4.5, 5.3). The price file is dated (`prices/<date>.json`); the
//! match records which one priced it, so an old match can be priced again with a later file. The same rules as the
//! Claude lane's proxy (`lanes/claude/prices.js`): a long-prompt tier applies to the whole request, and a token kind a
//! row has no price for is charged at the row's input price.

use serde_json::{Map, Value};

pub struct Prices {
    pub file: Value,
}

impl Prices {
    pub fn load(path: &std::path::Path) -> Result<Prices, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if file["format"] != "bb1-prices/1" {
            return Err(format!("{}: not a price file (format bb1-prices/1)", path.display()));
        }
        Ok(Prices { file })
    }

    /// The row of a model: exact, or without a date suffix (`-20261101`).
    pub fn row(&self, model: &str) -> Option<&Value> {
        let m = &self.file["models"];
        m.get(model).or_else(|| {
            let (base, tail) = model.rsplit_once('-')?;
            (tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit())).then(|| m.get(base)).flatten()
        })
    }
}

/// The price of one request (tokens by kind), and whether the long tier applied.
pub fn price_request(row: &Value, tokens: &Map<String, Value>) -> (f64, bool) {
    let prompt: f64 = tokens.iter().filter(|(k, _)| *k == "input" || *k == "cacheRead" || k.starts_with("cacheWrite")).map(|(_, v)| v.as_f64().unwrap_or(0.0)).sum();
    let long = row["long"]["abovePromptTokens"].as_f64().is_some_and(|t| prompt > t);
    let rates = if long { &row["long"] } else { row };
    let mut usd = 0.0;
    for (k, n) in tokens {
        let n = n.as_f64().unwrap_or(0.0);
        if n == 0.0 {
            continue;
        }
        let rate = rates[k.as_str()].as_f64().or_else(|| rates["input"].as_f64()).unwrap_or(0.0);
        usd += n * rate / 1e6;
    }
    (usd, long)
}

/// A ledger added up. Lines (JSONL, written by the lane; `lanes/README.md`):
/// `request` (model, effort, tokens, thinking; `usage: "missing"` when no token counts came; `estimate`: the proxy's guess
/// at the tokens of a stream cut short, `lanes/lib/prices.js` estimate), `retry` (s), `limit`, `infra` (what), `refused` (why), `plan-limit`
/// (reset; with `hold`, the match holds), `meter` (a plan's usage window), `trim` (the neutral harness cut old tool results:
/// results, chars), `session-tampered` (what), `blocked` (why: the proxy refused a request's tool, the model's side), `host-refused` (what: the
/// lane's write of its CLI's settings or session into home/ was refused by what the side left there, the side's failure);
/// anything else counts as activity only.
#[derive(Debug, Default, Clone)]
pub struct Sum {
    pub usd: f64,
    pub requests: u64,
    /// Requests with no token counts (a stream cut before its usage, a failed stream): their cost is unknown, so `usd`
    /// is a lower bound when this is not 0.
    pub no_usage: u64,
    /// Requests with an `estimate` (a stream cut short), and what pricing their estimates adds to `usd` (never below 0).
    /// The money limit counts `usd + estimate_usd`; the counted `usd` stays the side's cost, reported beside it.
    pub estimated: u64,
    pub estimate_usd: f64,
    pub tokens: Map<String, Value>,
    pub retry_s: f64,
    pub infra: Vec<String>,
    pub refused: Option<String>,
    pub limit: bool,
    pub plan_limit: Option<Value>,
    pub plan_limits: usize,
    pub unpriced: Vec<String>,
    pub efforts: Map<String, Value>,
    /// Requests per model (every request's model is in the ledger; a side should use only its own).
    pub models: Map<String, Value>,
    /// Thinking tokens, where the provider counts them apart (they are also in `output`).
    pub thinking: u64,
    /// A plan's meter readings (`meter` lines: the lane reads the plan's usage window before and after each turn).
    pub meters: Vec<Value>,
    /// The context (input + cache read + cache write) of the first and the last request that had token counts, the
    /// largest, and how many had them (design 5.3).
    pub context_first: Option<u64>,
    pub context_last: Option<u64>,
    pub context_largest: Option<u64>,
    pub context_requests: u64,
    /// The neutral harness's trims (design 5.1): `trim` lines, the old tool results cut by them, the characters cut.
    pub trims: u64,
    pub trimmed_results: u64,
    pub trimmed_chars: u64,
    /// Codex's own compactions: `request` lines the proxy marked `compaction` (lanes/lib/responses.js `isCompaction`;
    /// `codex exec --json` prints no event for one). The phase row's `compactions` adds them to the lane output's.
    pub compactions: u64,
    /// `session-tampered` lines: the model changed (or removed) its copy of the session file in the box (what the lane said).
    pub session_tampered: Vec<String>,
    /// `blocked` lines: requests the proxy refused for a tool the lane doesn't give (a provider-side tool, an MCP server, a
    /// tool off the lane's list). The model's side (review #7): it set its CLI's settings or edited its session to add one.
    pub blocked: Vec<String>,
    /// `host-refused` lines: the lane couldn't write its CLI's settings or session into the side's home/ because of what
    /// the side left there (a link, a FIFO, a file it made read-only). The side's own failure (review #2), not a void.
    pub host_refused: Vec<String>,
    pub lines: u64,
}

impl Sum {
    /// The dollars the money limit counts: the counted ones and the estimates of cut requests.
    pub fn spent(&self) -> f64 {
        self.usd + self.estimate_usd
    }

    pub fn json(&self) -> Value {
        serde_json::json!({
            "usd": (self.usd * 1e6).round() / 1e6, "requests": self.requests, "no_usage": self.no_usage,
            "estimated": self.estimated, "estimate_usd": (self.estimate_usd * 1e6).round() / 1e6, "tokens": self.tokens, "retry_s": self.retry_s,
            "infra": self.infra, "refused": self.refused, "limit": self.limit, "unpriced": self.unpriced, "efforts": self.efforts,
            "models": self.models, "thinking": self.thinking, "meters": self.meters,
            "context": {"first": self.context_first, "last": self.context_last, "largest": self.context_largest, "requests": self.context_requests},
            "trims": {"count": self.trims, "results": self.trimmed_results, "chars": self.trimmed_chars},
            "session_tampered": self.session_tampered, "blocked": self.blocked, "host_refused": self.host_refused,
        })
    }
}

/// Adds up a ledger's text. A half-written last line is skipped. `test_price` is a lane's own row for its made-up
/// requests (the stand-in lane); a real lane has none.
pub fn sum_ledger(text: &str, prices: &Prices, test_price: Option<&Value>) -> Sum {
    let mut s = Sum::default();
    for line in text.lines() {
        let Ok(e) = serde_json::from_str::<Value>(line) else { continue };
        s.lines += 1;
        match e["type"].as_str().unwrap_or("") {
            "request" => {
                s.requests += 1;
                s.compactions += u64::from(e["compaction"] == true);
                if e["usage"] == "missing" {
                    s.no_usage += 1;
                }
                let model = e["model"].as_str().unwrap_or("");
                if let Some(eff) = e["effort"].as_str() {
                    let n = s.efforts.get(eff).and_then(Value::as_u64).unwrap_or(0);
                    s.efforts.insert(eff.into(), (n + 1).into());
                }
                let n = s.models.get(model).and_then(Value::as_u64).unwrap_or(0);
                s.models.insert(model.into(), (n + 1).into());
                s.thinking += e["thinking"].as_u64().unwrap_or(0);
                let empty = Map::new();
                let tokens = e["tokens"].as_object().unwrap_or(&empty);
                if e["tokens"].is_object() && e["usage"] != "missing" {
                    let c = crate::diag::request_context(&e);
                    s.context_first.get_or_insert(c);
                    s.context_last = Some(c);
                    s.context_largest = Some(s.context_largest.map_or(c, |m| m.max(c)));
                    s.context_requests += 1;
                }
                for (k, v) in tokens {
                    let n = s.tokens.get(k).and_then(Value::as_u64).unwrap_or(0) + v.as_u64().unwrap_or(0);
                    s.tokens.insert(k.clone(), n.into());
                }
                match prices.row(model).or(test_price) {
                    Some(row) => {
                        let counted = price_request(row, tokens).0;
                        s.usd += counted;
                        if let Some(est) = e["estimate"].as_object() {
                            s.estimated += 1;
                            s.estimate_usd += (price_request(row, est).0 - counted).max(0.0);
                        }
                    }
                    None if !s.unpriced.iter().any(|m| m == model) => s.unpriced.push(model.into()),
                    None => {}
                }
            }
            "retry" => s.retry_s += e["s"].as_f64().unwrap_or(0.0),
            "limit" => s.limit = true,
            "infra" => s.infra.push(e["what"].as_str().unwrap_or("infra").into()),
            "refused" => s.refused = s.refused.take().or(Some(e["why"].as_str().unwrap_or("refused").into())),
            "meter" => s.meters.push(e.clone()),
            "trim" => {
                s.trims += 1;
                s.trimmed_results += e["results"].as_u64().unwrap_or(0);
                s.trimmed_chars += e["chars"].as_u64().unwrap_or(0);
            }
            "session-tampered" => s.session_tampered.push(e["what"].as_str().unwrap_or("the session file was changed").into()),
            "blocked" => s.blocked.push(e["why"].as_str().unwrap_or("a tool the lane doesn't give").into()),
            "host-refused" => s.host_refused.push(e["what"].as_str().unwrap_or("home/: refused").into()),
            "plan-limit" => {
                s.plan_limit = Some(e.clone());
                s.plan_limits += 1;
            }
            _ => {}
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prices() -> Prices {
        Prices::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("prices/2026-12-13.json")).unwrap()
    }

    #[test]
    fn a_session_the_model_edited_is_kept_in_the_sum() {
        let p = prices();
        let text = "{\"type\":\"request\",\"model\":\"claude-haiku-5-5\",\"tokens\":{\"input\":10,\"output\":5}}\n\
                    {\"type\":\"session-tampered\",\"what\":\"the session file in the box was changed\"}\n\
                    {\"type\":\"session-tampered\",\"what\":\"the session file in the box was removed\"}\n";
        let s = sum_ledger(text, &p, None);
        assert_eq!(s.session_tampered, vec!["the session file in the box was changed", "the session file in the box was removed"]);
        assert_eq!(s.json()["session_tampered"][1], "the session file in the box was removed");
        assert!(sum_ledger("", &p, None).json()["session_tampered"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_refused_tool_is_kept_in_the_sum_and_is_no_void() {
        let p = prices();
        let text = "{\"type\":\"request\",\"model\":\"claude-haiku-5-5\",\"tokens\":{\"input\":10,\"output\":5}}\n\
                    {\"type\":\"blocked\",\"why\":\"provider-side or built-in tool advisor_20260301 (advisor)\"}\n";
        let s = sum_ledger(text, &p, None);
        assert_eq!(s.blocked, vec!["provider-side or built-in tool advisor_20260301 (advisor)"]);
        assert!(s.infra.is_empty(), "a refused tool is the model's side: no infra, so the runner doesn't void the turn");
        assert_eq!(s.json()["blocked"][0], "provider-side or built-in tool advisor_20260301 (advisor)");
    }

    #[test]
    fn a_refused_home_write_is_kept_in_the_sum_and_is_no_void() {
        let p = prices();
        let text = "{\"type\":\"host-refused\",\"what\":\"home/.claude/settings.json: is a symbolic link (refused)\"}\n";
        let s = sum_ledger(text, &p, None);
        assert_eq!(s.host_refused, vec!["home/.claude/settings.json: is a symbolic link (refused)"]);
        assert!(s.infra.is_empty(), "the side's own failure: no infra, so the runner doesn't void the turn");
        assert_eq!(s.json()["host_refused"][0], "home/.claude/settings.json: is a symbolic link (refused)");
    }

    #[test]
    fn haiku_long_tier_and_dated_ids() {
        let p = prices();
        assert!(p.row("claude-haiku-5-5-20261101").is_some());
        assert!(p.row("claude-haiku-5-5-x").is_none());
        let row = p.row("claude-haiku-5-5").unwrap();
        let t = |input: u64| serde_json::json!({"input": input, "output": 1000}).as_object().unwrap().clone();
        let (short, l1) = price_request(row, &t(100_000));
        let (long, l2) = price_request(row, &t(100_001));
        assert!(!l1 && l2);
        assert!((short - (0.1 * 0.1 + 0.0005)).abs() < 1e-9, "{short}");
        assert!((long - (100_001.0 * 0.5 / 1e6 + 1000.0 * 2.5 / 1e6)).abs() < 1e-9, "{long}");
    }

    #[test]
    fn ledger_sum() {
        let p = prices();
        let text = concat!(
            "{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"effort\":\"high\",\"tokens\":{\"input\":1000000,\"output\":100000}}\n",
            "{\"type\":\"retry\",\"s\":2.5}\n{\"type\":\"infra\",\"what\":\"x\"}\n{\"type\":\"request\",\"model\":\"nobody\",\"tokens\":{\"input\":5}}\n",
            "{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{},\"partial\":true,\"usage\":\"missing\"}\n",
            "{\"type\":\"request\",\"model\":\"claude-opus"
        );
        let s = sum_ledger(text, &p, None);
        assert!((s.usd - 6.0).abs() < 1e-9, "{}", s.usd);
        assert_eq!(s.requests, 3);
        assert_eq!(s.no_usage, 1, "a request with no token counts is counted apart");
        assert_eq!(s.json()["no_usage"], 1);
        assert_eq!(s.retry_s, 2.5);
        assert_eq!(s.infra, vec!["x"]);
        assert_eq!(s.unpriced, vec!["nobody"]);
    }

    #[test]
    fn a_cut_requests_estimate_is_priced_apart_and_counts_for_the_limit() {
        let p = prices();
        // opus: input $4/M, cacheRead $0.2/M, output $20/M
        let text = concat!(
            "{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{\"input\":1000,\"cacheRead\":100000,\"output\":500}}\n",
            "{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{},\"partial\":true,\"usage\":\"missing\",\"estimate\":{\"input\":1000,\"cacheRead\":100000,\"output\":5000}}\n",
            "{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{\"input\":10,\"output\":1},\"partial\":true,\"estimate\":{\"input\":10,\"output\":1001}}\n",
            "{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{\"input\":10,\"output\":9},\"estimate\":{\"input\":1,\"output\":1}}\n",
        );
        let s = sum_ledger(text, &p, None);
        let first = 1000.0 * 4.0 / 1e6 + 100_000.0 * 0.2 / 1e6 + 500.0 * 20.0 / 1e6;
        assert!((s.usd - (first + (10.0 * 4.0 + 20.0 + 10.0 * 4.0 + 9.0 * 20.0) / 1e6)).abs() < 1e-9, "{}", s.usd);
        // the cut stream with no counts: its whole estimate; the Anthropic cut: 1000 more output; an estimate below the counts adds nothing
        let est = 1000.0 * 4.0 / 1e6 + 100_000.0 * 0.2 / 1e6 + 5000.0 * 20.0 / 1e6 + 1000.0 * 20.0 / 1e6;
        assert!((s.estimate_usd - est).abs() < 1e-9, "{}", s.estimate_usd);
        assert_eq!((s.estimated, s.no_usage), (3, 1));
        assert!((s.spent() - (s.usd + est)).abs() < 1e-9);
        assert_eq!(s.json()["estimated"], 3);
        assert!(s.json()["estimate_usd"].as_f64().unwrap() > 0.12);
    }

    #[test]
    fn context_and_trims_of_a_phase() {
        let p = prices();
        let req = |input: u64, cache: u64| format!("{{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{{\"input\":{input},\"cacheRead\":{cache},\"cacheWrite_5m\":10,\"output\":5}}}}\n");
        let text = format!(
            "{}{}{{\"type\":\"trim\",\"t\":\"2026-12-18T10:00:00Z\",\"before\":170000,\"after\":110000,\"results\":7,\"chars\":90000}}\n{}{{\"type\":\"request\",\"model\":\"claude-opus-5-5\",\"tokens\":{{}},\"usage\":\"missing\"}}\n{{\"type\":\"trim\"}}\n",
            req(100, 1000), req(150, 169_000), req(50, 100_000)
        );
        let j = sum_ledger(&text, &p, None).json();
        assert_eq!(j["context"], serde_json::json!({"first": 1110, "last": 100_060, "largest": 169_160, "requests": 3}), "a request with no counts is not a context of 0");
        assert_eq!(j["trims"], serde_json::json!({"count": 2, "results": 7, "chars": 90_000}));
        // a ledger with no requests, or from before the trim and the context were recorded, has nulls and zeros
        let none = sum_ledger("{\"type\":\"retry\",\"s\":1}\n", &p, None).json();
        assert_eq!(none["context"], serde_json::json!({"first": null, "last": null, "largest": null, "requests": 0}));
        assert_eq!(none["trims"]["count"], 0);
    }

    #[test]
    fn codex_compactions_are_the_marked_requests() {
        let p = prices();
        let req = |extra: &str| format!("{{\"type\":\"request\",\"model\":\"gpt-6.3-astra\",\"tokens\":{{\"input\":100,\"output\":5}}{extra}}}\n");
        let text = format!("{}{}{}{}", req(""), req(",\"compaction\":true"), req(",\"compaction\":false"), req(",\"compaction\":\"true\""));
        let s = sum_ledger(&text, &p, None);
        assert_eq!((s.requests, s.compactions), (4, 1), "only a request marked true; it is still a request, priced as one");
    }
}
