'use strict';
// Dollars at list price from a ledger (design 4.5, 5.3). Copied from Screeps Bench; the proxy uses it for the money
// limit. src/prices.rs is the runner's copy of the same rules. The price file is dated (prices/<date>.json).
const fs = require('fs');

function load(file) {
    const p = JSON.parse(fs.readFileSync(file, 'utf8'));
    if (p.format !== 'bb1-prices/1') throw new Error(`${file}: not a price file`);
    return p;
}

/** The row for a model, or null. A test lane may bring its own row (lane.json testPrice); real lanes may not. */
function row(prices, model) {
    return (prices.models && prices.models[model]) || null;
}

/**
 * Price one request. tokens = {input, output, cacheRead, cacheWrite_5m, ...}. Returns {usd, tier, warnings}.
 * The long tier applies to the whole request when the prompt (input + cacheRead + cache writes) is over its threshold.
 */
function priceRequest(r, tokens) {
    const prompt = Object.entries(tokens).filter(([k]) => k === 'input' || k === 'cacheRead' || k.startsWith('cacheWrite')).reduce((a, [, v]) => a + (v || 0), 0);
    const long = r.long && prompt > r.long.abovePromptTokens;
    const rates = long ? r.long : r;
    let usd = 0;
    const warnings = [];
    for (const [k, n] of Object.entries(tokens)) {
        if (!n) continue;
        let rate = rates[k];
        if (typeof rate !== 'number') { rate = rates.input; warnings.push(`no price for ${k}: charged at input`); }
        usd += n * rate / 1e6;
    }
    return { usd, tier: long ? 'long' : 'standard', warnings };
}

/** Characters per token, for the proxy's guesses: a request body's bytes, a cut stream's text (design 4.5). */
const CHARS_PER_TOKEN = 4;
/** The output a request in flight reserves: a long reply, or the request's own cap (max_tokens, max_output_tokens) when
 * that is smaller. Not the worst case: reserving a whole 64k cap would hold Claude Code's parallel subagents from a third
 * of the way to the limit. With it, a flood of requests sent together is bounded by about limit / (prompt + this). */
const RESERVE_OUTPUT = 8000;

const PROMPT_KINDS = (k) => k === 'input' || k === 'cacheRead' || k.startsWith('cacheWrite');
const promptOf = (tokens) => Object.entries(tokens || {}).filter(([k]) => PROMPT_KINDS(k)).reduce((a, [, v]) => a + (v || 0), 0);

/**
 * The proxy's guess at the tokens of one request whose real counts are missing or cut short (a stream cut before its
 * usage came, or a request still in flight). {counted, lastPrompt, bodyBytes, seenChars, output}:
 *   - prompt: the counted prompt when the stream gave one (Anthropic counts it at the start); else the last counted
 *     prompt of the phase (`lastPrompt`, from the ledger: the context only grows within a turn), with its split into
 *     cached and not; else the body's bytes / CHARS_PER_TOKEN, all uncached.
 *   - output: `output` when given (a reservation), else the larger of the counted output and the text the proxy saw
 *     stream by (`seenChars` / CHARS_PER_TOKEN). Hidden reasoning never streams, so this part is a floor.
 */
function estimate({ counted = {}, lastPrompt = null, bodyBytes = 0, seenChars = 0, output = null }) {
    const t = {};
    if (promptOf(counted) > 0) for (const [k, v] of Object.entries(counted)) { if (PROMPT_KINDS(k)) t[k] = v; }
    else if (lastPrompt && promptOf(lastPrompt) > 0) Object.assign(t, lastPrompt);
    else t.input = Math.ceil(bodyBytes / CHARS_PER_TOKEN);
    t.output = output !== null ? output : Math.max(counted.output || 0, Math.ceil(seenChars / CHARS_PER_TOKEN));
    return t;
}

/**
 * Read a ledger (JSONL, written by the lane) and add it up. Lines:
 *   {"type":"request","t":ISO,"model":ID,"effort":E,"tokens":{...}}     one model request (`usage: "missing"`: no token
 *                                         counts came, its cost is unknown: counted in noUsage; `estimate`: {...}: the
 *                                         proxy's guess at the tokens of a stream cut short, priced into estimateUsd)
 *   {"type":"retry","t":ISO,"s":N}       time lost to a provider error (429, 529...) and its retry
 *   {"type":"pause-start","t":ISO}       a pause for a plan's usage window began (the phase clock stops)
 *   {"type":"pause","t":ISO,"s":N}       time paused for a plan's usage window (not counted against the phase)
 *   {"type":"cap","t":ISO,"why":"..."}   a plan lane's cap (the night ends, the night's share of the week): cut it
 *   {"type":"window-out","t":ISO,"why":"..."}  a plan's window ran out once more than the lane may pause: cut it
 *   {"type":"limit","t":ISO,"what":"money"}    the proxy refused a request at the phase's money limit
 *   {"type":"infra","t":ISO,"what":"..."}  our side failed (gateway down...): the session is void
 *   {"type":"refused","t":ISO,"why":"..."} the model declined or the provider blocked the task
 *   anything else: activity only
 * modelRow(model) -> price row or null. A request for a model with no row is an error the runner turns into a void
 * (design 7.1: no price row, no session).
 */
function sumLedger(text, modelRow) {
    // usd prices the counted tokens; estimateUsd is what the estimates of cut requests add on top (the money limit
    // counts both); lastPrompt is the prompt of the last request with counts (for the next estimate)
    const out = { usd: 0, estimateUsd: 0, estimated: 0, lastPrompt: null, requests: 0, noUsage: 0, tokens: {}, byModel: {}, retryS: 0, pausedS: 0, pauses: 0, pauseOpen: null, infra: [], refused: null, unpriced: [], warnings: [], efforts: {}, lastT: null,
        cap: null, windowOut: null, limit: null };
    for (const line of text.split('\n')) {
        if (!line.trim()) continue;
        let e;
        try { e = JSON.parse(line); } catch (err) { continue; } // a half-written last line
        if (e.t) out.lastT = e.t;
        if (e.type === 'request') {
            const r = modelRow(e.model);
            out.requests++;
            if (e.usage === 'missing') out.noUsage++;
            else if (e.tokens && promptOf(e.tokens) > 0) out.lastPrompt = Object.fromEntries(Object.entries(e.tokens).filter(([k]) => PROMPT_KINDS(k)));
            if (e.effort) out.efforts[e.effort] = (out.efforts[e.effort] || 0) + 1;
            const m = out.byModel[e.model] = out.byModel[e.model] || { usd: 0, requests: 0, tokens: {} };
            m.requests++;
            for (const [k, n] of Object.entries(e.tokens || {})) {
                out.tokens[k] = (out.tokens[k] || 0) + (n || 0);
                m.tokens[k] = (m.tokens[k] || 0) + (n || 0);
            }
            if (!r) { if (!out.unpriced.includes(e.model)) out.unpriced.push(e.model); continue; }
            const p = priceRequest(r, e.tokens || {});
            out.usd += p.usd; m.usd += p.usd;
            if (e.estimate && typeof e.estimate === 'object') { out.estimated++; out.estimateUsd += Math.max(0, priceRequest(r, e.estimate).usd - p.usd); }
            for (const w of p.warnings) if (!out.warnings.includes(w)) out.warnings.push(w);
        } else if (e.type === 'retry') out.retryS += +e.s || 0;
        else if (e.type === 'pause') { out.pausedS += +e.s || 0; out.pauseOpen = null; }
        else if (e.type === 'pause-start') { out.pauses++; out.pauseOpen = e.t || null; }
        else if (e.type === 'cap') out.cap = out.cap || e.why || 'cap';
        else if (e.type === 'window-out') out.windowOut = out.windowOut || e.why || 'window-out';
        else if (e.type === 'limit') out.limit = out.limit || e.what || 'money';
        else if (e.type === 'infra') out.infra.push(e.what || 'infra');
        else if (e.type === 'refused') out.refused = e.why || 'refused';
    }
    out.usd = Math.round(out.usd * 1e6) / 1e6;
    out.estimateUsd = Math.round(out.estimateUsd * 1e6) / 1e6;
    return out;
}

module.exports = { load, row, priceRequest, sumLedger, estimate, promptOf, CHARS_PER_TOKEN, RESERVE_OUTPUT };
