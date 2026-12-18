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

/**
 * Read a ledger (JSONL, written by the lane) and add it up. Lines:
 *   {"type":"request","t":ISO,"model":ID,"effort":E,"tokens":{...}}     one model request (`usage: "missing"`: no token
 *                                         counts came, its cost is unknown: counted in noUsage)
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
    const out = { usd: 0, requests: 0, noUsage: 0, tokens: {}, byModel: {}, retryS: 0, pausedS: 0, pauses: 0, pauseOpen: null, infra: [], refused: null, unpriced: [], warnings: [], efforts: {}, lastT: null,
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
    return out;
}

module.exports = { load, row, priceRequest, sumLedger };
