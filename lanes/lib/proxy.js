'use strict';
// The lanes' proxy (design 4.2), shared by every lane that runs a CLI against an HTTP model API. Copied from Screeps
// Bench's lane and made generic: how the login goes on a request is the lane's own module (--auth FILE), so this file
// knows no login scheme. One per turn, outside the model's box. The box's CLI reaches only this proxy's unix socket
// (through box/bridge.js), and the proxy forwards to the upstream with the lane's login. What it does:
//   - Login: reads the secret once, from a file (--token-file: mode 600, owned by this user) or from an environment
//     variable (--token-env NAME, then removed from this process's environment). It is never logged; only the first
//     12 hex of its sha256 are recorded. The auth module puts it on every forwarded request; whatever login the box's
//     CLI sent is dropped first. The secret never enters the box.
//   - Forwards only the model's endpoints, under the upstream's own path (an upstream of https://host/anthropic gets
//     /anthropic/v1/messages). Everything else gets 404 (logged). The endpoints and what a request and a response carry
//     are the protocol's: --protocol anthropic (the default: POST /v1/messages and /v1/messages/count_tokens) or
//     --protocol responses (OpenAI's Responses API, for Codex: POST /responses; responses.js).
//   - With --model, forwards requests for that model only: a side uses its own model alone, and a request for any other
//     (a CLI's background "small model" request) is refused and written to the ledger as `off-model`.
//   - Refuses provider-side tools (any tool with a `type` other than "custom": web search, web fetch, code execution…),
//     MCP servers and containers, and any client tool that isn't on the lane's list: a `blocked` line. That is the
//     model's side, not a void (review #7): the pinned CLI with the lane's flags sends exactly the
//     lane's tools, and the model can change what it sends from its own folders (Claude Code's settings `env` and
//     `advisorModel`, Codex's session rollout; tools/settings-probe.js). A void there would let a model void its
//     own bad turns, and with two resumes the whole match.
//   - Refuses requests for a model with no price row and, past the phase's money limit (the ledger priced with the price
//     file, its estimates included, >= --limit-usd), every request: a `limit` line.
//   - Requests sent together: each one forwarded reserves money until its line is written (its prompt as estimated,
//     and RESERVE_OUTPUT of output or its own cap when smaller, prices.js). While what is spent and what the others in flight reserve
//     reaches the limit, a new request is held, unanswered, and goes on (or is refused) once they end. Logged only.
//   - Refuses every request while control/closed exists (the runner ended the turn): its text is the reason.
//   - Counts each response's tokens (the stream's message_start and message_delta usage, or a JSON body's usage) and
//     appends a `request` line to the lane's ledger: the runner prices it (src/prices.rs; prices.js here is the same).
//   - A 429/5xx/529 or a failed connection writes an `upstream-error` line; the time until the next request is a
//     `retry` line. When the auth module says an error is the plan's usage window (planLimit), it is a `plan-limit`
//     line instead: the runner pauses the turn. When it says `hold` (the plan's window is empty), the line has
//     `hold: true` and the runner holds the whole match until the window has room (both clocks stopped). An error
//     inside a 200 stream (an SSE `error` event) is checked the same way.
//     That error is the provider failing (an `upstream-error` line with status 200 after the request line), unless it
//     is the request's own (OWN_ERRORS: its context is too long, its prompt was refused).
//   - A 401 or 403 is the upstream refusing the benchmark's login: an `infra` line (our side; the turn is void).
//   - Each request line has the model, the effort and thinking the CLI sent, its max_tokens, the model the response
//     reports (modelReported), and the thinking tokens
//     when the provider counts them apart (usage.output_tokens_details.thinking_tokens; they are in `output` too).
//     A request line with no token counts at all (a stream cut before its usage came, a failed stream) has
//     `usage: "missing"`: its cost is unknown, so the phase's cost is a lower bound. A stream cut short (`partial`),
//     or one with no usage that streamed output, also has `estimate`: the proxy's guess at its tokens (prices.js
//     estimate). The money limit counts it; the runner reports it beside the counted cost.
//   - At SIGTERM/SIGINT/SIGHUP, every request still in flight writes its line (partial, with its estimate) first.
//   - A body it can't read (over MAX_BODY, not JSON, a shape the checks don't expect) gets a 400 or 413 and nothing in
//     the ledger: the box can send any bytes to its proxy, and none of them may stop the proxy or void the turn. So does
//     an output cap (max_tokens) that is not a positive whole number: it would reserve a negative sum of the money limit.
//   - What the box sends is bounded, so it can't make the proxy write or hold without end:
//       a string in a log or ledger line is cut to CLIP characters, never inside a surrogate pair, and a lone surrogate
//         becomes U+FFFD (the Rust reader skips a line that has one);
//       the log has a byte budget for one run (--max-log-bytes, LOG_MAX_BYTES): its last line says it is full, then it
//         writes nothing more. The ledger is never cut short of what costs money (request, upstream-error, retry, limit,
//         plan-limit). The lines only the box can make (blocked, off-model, a request for a model with no price) stop
//         after BOX_LINES of each kind, with one line that says so;
//       at most --max-connections sockets are open (the rest are dropped), and at most --max-pending requests are in the
//         proxy at once (the next gets a 400, the model's own error, never a void). A request counts until its work
//         ends: when the box hangs up before the provider answers, the request to the provider is stopped and its
//         prompt is charged as an estimate (a `request` line, partial), like a stream cut at shutdown. So at most
//         --max-pending bodies (each up to MAX_BODY) are held or forwarded at once.
//
// The auth module exports `apply(headers, secret)` (sets the login headers on a request whose login headers were
// removed), optionally `read(file)` (a login that is more than one line: it reads
// the file, with the checks of login-file.js, and returns what `apply` needs; the proxy calls it again for each request,
// so a login renewed on disk is used; with `fingerprint(secret)` for the log), optionally `planLimit(status, headers, error)` (null, or {reset_unix, claim, hold, why}; `error` is the
// error body's JSON when there is one) and optionally `meter` ({path, parse(json)}: a plan's usage meter, read with
// --meter).
//
// Usage: node proxy.js --listen SOCK --upstream https://…|unix:/path --auth AUTH.js (--token-file F | --token-env NAME)
//          [--protocol anthropic|responses] --ledger F --limit-usd N --prices prices.json --control DIR --log F [--tools Bash,Read,...] [--model ID]
//        node proxy.js --meter --upstream URL --auth AUTH.js --token-file F
//          reads the plan's meter once (GET the auth module's meter.path on the upstream's host, with the login) and
//          prints one JSON line: the reading, or {"error": why} with exit 1. The login is never printed.
const fs = require('fs');
const http = require('http');
const https = require('https');
const crypto = require('crypto');
const path = require('path');
const prices = require('./prices');
const sock = require('./sock');
const loginFile = require('./login-file');
const responses = require('./responses');

/** The largest request body the proxy reads, as sent and once decompressed (a 413 or a 400 past them). */
const MAX_BODY = 32 * 1024 * 1024;
const MAX_DECODED = 64 * 1024 * 1024;
/** Errors inside a 200 stream that are the request's own, not the provider failing (OpenAI codes, Anthropic types). */
/** How often a request held by the money reservations is looked at again (ms). */
const HOLD_POLL_MS = 200;
/** A string in a log or ledger line is cut to this many characters: the model controls what a request says. */
const CLIP = 200;
/** How many sockets the proxy keeps open, and how many requests it holds or forwards at once (--max-connections, --max-pending). */
const MAX_CONNECTIONS = 64, MAX_PENDING = 32;
/** One run's log may be this many bytes (--max-log-bytes); LOG_LAST of it is kept for the line that says the log is full. */
const LOG_MAX_BYTES = 20 * 1024 * 1024, LOG_LAST = 400;
/** How many lines of each kind only the box can make (blocked, off-model, a model with no price) one ledger takes. */
const BOX_LINES = 100;
const OWN_ERRORS = new Set(['context_length_exceeded', 'invalid_prompt', 'invalid_request_error']);
const isObj = (x) => !!x && typeof x === 'object' && !Array.isArray(x);
/** A UTF-16 unit that is half of a surrogate pair with no other half: JSON writes it as \udXXX, and serde_json refuses that line. */
const LONE_HALF = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g;
/** A string cut to CLIP characters with a marker of how many were left out (never inside a surrogate pair), and with any
 * lone half of a pair replaced by U+FFFD, so the line is text any reader takes; anything else as it is. */
const clip = (s) => {
    if (typeof s !== 'string') return s;
    if (s.length <= CLIP) return s.replace(LONE_HALF, '\ufffd');
    let n = CLIP;
    if (s.charCodeAt(n - 1) >= 0xd800 && s.charCodeAt(n - 1) <= 0xdbff) n--; // the pair's first half: leave it out whole
    return `${s.slice(0, n).replace(LONE_HALF, '\ufffd')}…[+${s.length - n} chars]`;
};
/** Every string in a value cut by `clip`, through lists and objects: what the proxy writes to a file. */
const clipAll = (x) => (typeof x === 'string' ? clip(x) : Array.isArray(x) ? x.map(clipAll) : isObj(x) ? Object.fromEntries(Object.entries(x).map(([k, v]) => [k, clipAll(v)])) : x);
/** A string, or null: what a request says about its effort and thinking is logged only when it is text. */
const textOrNull = (x) => (typeof x === 'string' ? x : null);
/** Why an output cap can't be used, or null: it must be absent or a positive whole number (a negative one reserves a negative sum). */
const badCap = (n) => (n === null || (Number.isSafeInteger(n) && n > 0) ? null : 'the output cap (max_tokens, max_output_tokens) must be a positive whole number');

function args(argv) {
    const o = {};
    while (argv.length) {
        const k = argv.shift();
        if (!k.startsWith('--')) throw new Error(`proxy: unknown argument ${k}`);
        if (k === '--meter') { o.meter = true; continue; }
        o[k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = argv.shift();
    }
    const need = o.meter ? ['upstream', 'auth'] : ['listen', 'upstream', 'auth', 'ledger', 'limitUsd', 'prices', 'control', 'log'];
    for (const k of need) if (!o[k]) throw new Error(`proxy: need --${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`);
    if (!o.tokenFile === !o.tokenEnv) throw new Error('proxy: need --token-file or --token-env (one of them)');
    if (o.protocol && !PROTOCOLS[o.protocol]) throw new Error(`proxy: --protocol ${o.protocol} (anthropic or responses)`);
    for (const k of ['maxConnections', 'maxPending', 'maxLogBytes']) if (o[k] !== undefined && !(Number.isInteger(+o[k]) && +o[k] > 0)) throw new Error(`proxy: --${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)} ${o[k]} is not a positive whole number`);
    return o;
}

/** The token from an environment variable, which is then removed from this process's environment. Never printed. */
function envToken(name) {
    const t = (process.env[name] || '').trim();
    delete process.env[name];
    if (!t || /\s/.test(t)) throw new Error(`the environment variable ${name} must hold the token and nothing else`);
    return t;
}

/** Read the token file: it must be a regular file (not a link), owned by us, mode 600 or stricter. Never printed. */
function readToken(file) {
    loginFile.check(file);
    const t = fs.readFileSync(file, 'utf8').trim();
    if (!t || /\s/.test(t)) throw new Error(`${file} must hold the token on one line and nothing else`);
    return t;
}

/** The price file's model id for what the CLI sent: exact, or without a date suffix (-20261101). */
function priceId(P, model) {
    if (!model) return null;
    if (prices.row(P, model)) return model;
    const m = model.replace(/-\d{8}$/, '');
    return prices.row(P, m) ? m : null;
}

/** Why a request body is refused, or null. Pure: the tests call it with made-up bodies. */
function refuseBody(j, allowedTools) {
    for (const t of j.tools || []) {
        if (t.type && t.type !== 'custom') return `provider-side or built-in tool ${t.type}${t.name ? ` (${t.name})` : ''}`;
        if (allowedTools && !allowedTools.includes(t.name)) return `tool ${t.name} is not on the lane's list`;
    }
    if (j.mcp_servers && j.mcp_servers.length) return 'MCP servers (mcp_servers)';
    if (j.container) return 'a provider container (container)';
    return null;
}

/** Why a body's shape can't be checked (the fields the checks read must be what they look for), or null. */
function badShape(j) {
    if (!isObj(j)) return 'the body is not a JSON object';
    if (j.model !== undefined && j.model !== null && typeof j.model !== 'string') return 'model is not a string';
    if (j.tools !== undefined && j.tools !== null && !(Array.isArray(j.tools) && j.tools.every(isObj))) return 'tools is not a list of objects';
    return null;
}

/** Token counts from a usage block, in the price file's kinds. A missing 5m/1h split counts as 5-minute writes. */
function tokensOf(u, prev = {}) {
    const t = Object.assign({}, prev);
    if (!u) return t;
    if (u.input_tokens !== undefined && u.input_tokens !== null) t.input = u.input_tokens;
    if (u.cache_read_input_tokens !== undefined && u.cache_read_input_tokens !== null) t.cacheRead = u.cache_read_input_tokens;
    if (u.cache_creation && (u.cache_creation.ephemeral_5m_input_tokens !== undefined || u.cache_creation.ephemeral_1h_input_tokens !== undefined)) {
        t.cacheWrite_5m = u.cache_creation.ephemeral_5m_input_tokens || 0;
        t.cacheWrite_1h = u.cache_creation.ephemeral_1h_input_tokens || 0;
    } else if (u.cache_creation_input_tokens !== undefined && u.cache_creation_input_tokens !== null) {
        t.cacheWrite_5m = u.cache_creation_input_tokens; t.cacheWrite_1h = 0;
    }
    if (u.output_tokens !== undefined && u.output_tokens !== null) t.output = u.output_tokens; // cumulative in message_delta
    return t;
}

/** Thinking tokens, when a usage block counts them apart (they are part of output_tokens), else `prev`. */
function thinkingOf(u, prev = null) {
    const n = u && u.output_tokens_details && u.output_tokens_details.thinking_tokens;
    return typeof n === 'number' ? n : prev;
}

/** Reads an SSE stream chunk by chunk and keeps the usage it carries (and an `error` event, if one comes). `seen` counts
 * the characters of the content deltas (text, thinking, tool input): a cut stream's output is estimated from them. */
function sseUsage() {
    let buf = '', tokens = {}, stop = null, model = null, error = null, thinking = null, seen = 0;
    return {
        push(chunk) {
            buf += chunk;
            let i;
            while ((i = buf.indexOf('\n')) >= 0) {
                const line = buf.slice(0, i).replace(/\r$/, ''); buf = buf.slice(i + 1);
                if (!line.startsWith('data:')) continue;
                let e; try { e = JSON.parse(line.slice(5).trim()); } catch (err) { continue; }
                if (e.type === 'message_start' && e.message) { tokens = tokensOf(e.message.usage, tokens); model = e.message.model || model; thinking = thinkingOf(e.message.usage, thinking); }
                else if (e.type === 'message_delta') { tokens = tokensOf(e.usage, tokens); thinking = thinkingOf(e.usage, thinking); if (e.delta && e.delta.stop_reason) stop = e.delta.stop_reason; }
                else if (e.type === 'content_block_delta' && e.delta) { for (const k of ['text', 'thinking', 'partial_json']) if (typeof e.delta[k] === 'string') seen += e.delta[k].length; }
                else if (e.type === 'error') error = e;
            }
        },
        get: () => ({ tokens, stop, model, error, thinking, seen }),
    };
}

/** What differs between the model APIs a lane can speak: its endpoints, what a request carries, what a response says. */
const PROTOCOLS = {
    anthropic: {
        modelPath: (p) => p === '/v1/messages' || p === '/v1/messages/count_tokens',
        isCount: (p) => p.endsWith('count_tokens'),
        parseBody: (raw) => JSON.parse(raw.toString('utf8')),
        badShape,
        describe: (j) => ({ effort: (j.output_config && j.output_config.effort) || null, thinking: (j.thinking && j.thinking.type) || null, maxTokens: j.max_tokens ?? null }),
        refuseBody, sseUsage,
        jsonUsage: (r) => ({ tokens: tokensOf(r.usage), thinking: thinkingOf(r.usage), model: r.model || null }),
        modelHeader: null,
    },
    responses: {
        modelPath: (p) => p === '/responses',
        isCount: () => false,
        parseBody: (raw, req) => responses.parseBody(raw, req.headers['content-encoding'], MAX_DECODED),
        badShape: responses.badShape,
        describe: (j) => ({ effort: (j.reasoning && j.reasoning.effort) || null, thinking: null, maxTokens: j.max_output_tokens ?? null, compaction: responses.isCompaction(j) }),
        refuseBody: responses.refuseBody, sseUsage: responses.sseUsage, jsonUsage: responses.jsonUsage,
        modelHeader: 'openai-model',
    },
};

/** Where the upstream is: {mod, host, port, socketPath, base (its path, without a trailing /)}. */
function upstreamOf(u) {
    if (u.startsWith('unix:')) return { socketPath: u.slice(5), mod: http, host: 'localhost', base: '' };
    const x = new URL(u);
    return { mod: x.protocol === 'https:' ? https : http, host: x.hostname, port: x.port || undefined, base: x.pathname.replace(/\/+$/, '') };
}

/** --meter: one reading of the plan's meter, printed as one JSON line. The login goes only on the request. */
function meterMain(o) {
    const done = (x, code) => { process.stdout.write(JSON.stringify(x) + '\n'); process.exit(code); };
    const auth = require(path.resolve(o.auth));
    let token;
    try { token = o.tokenEnv ? envToken(o.tokenEnv) : auth.read ? auth.read(o.tokenFile) : readToken(o.tokenFile); } catch (e) { return done({ error: `the login can't be used: ${e.message}` }, 1); }
    if (!auth.meter) return done({ error: 'this lane has no meter' }, 1);
    const up = upstreamOf(o.upstream);
    const h = { accept: 'application/json' };
    auth.apply(h, token);
    if (!up.socketPath) h.host = up.host;
    const req = up.mod.request({ socketPath: up.socketPath, host: up.host, port: up.port, method: 'GET', path: auth.meter.path, headers: h, timeout: 30000 }, (res) => {
        const b = [];
        res.on('data', (d) => b.push(d));
        res.on('end', () => {
            let j;
            try { j = JSON.parse(Buffer.concat(b).toString('utf8')); } catch (e) { return done({ error: `the meter answered ${res.statusCode}, not JSON` }, 1); }
            if (res.statusCode !== 200) return done({ error: `the meter answered ${res.statusCode}` }, 1);
            try { return done(Object.assign({ t: new Date().toISOString() }, auth.meter.parse(j)), 0); } catch (e) { return done({ error: `the meter's answer is not readable: ${e.message}` }, 1); }
        });
    });
    req.on('timeout', () => req.destroy(new Error('timeout')));
    req.on('error', (e) => done({ error: `the meter is unreachable (${e.code || e.message})` }, 1));
    req.end();
}

function main() {
    const o = args(process.argv.slice(2));
    if (o.meter) return meterMain(o);
    const iso = () => new Date().toISOString();
    // One run's log has a byte budget: a line that would take it past the budget (less the room for one last line) is
    // replaced by that last line, which says the log is full, and nothing is written after it.
    const maxLog = +o.maxLogBytes || LOG_MAX_BYTES;
    let logged = 0, logFull = false;
    const writeLog = (x) => {
        if (logFull) return;
        let text = JSON.stringify(Object.assign({ t: iso() }, x)) + '\n';
        if (logged + Buffer.byteLength(text) > maxLog - LOG_LAST) {
            logFull = true;
            text = JSON.stringify({ t: iso(), event: 'log-full', why: `this run's log is full (${maxLog} bytes): nothing more is written to it; the ledger goes on` }) + '\n';
        }
        fs.appendFileSync(o.log, text);
        logged += Buffer.byteLength(text);
    };
    const logLine = (x) => writeLog(clipAll(x));
    // The proxy's own events (its start, why it can't start) say what the operator's files are: nothing a request wrote.
    const logEvent = writeLog;
    const ledger = (x) => fs.appendFileSync(o.ledger, JSON.stringify(Object.assign({ t: iso() }, clipAll(x))) + '\n');
    // The lines only the box can make: BOX_LINES of each kind, then one that says the rest are not written (the log counts them).
    const boxSeen = {};
    const boxLedger = (x) => {
        const n = boxSeen[x.type] = (boxSeen[x.type] || 0) + 1;
        if (n <= BOX_LINES) return ledger(x);
        if (n === BOX_LINES + 1) {
            const why = `${BOX_LINES} lines of this kind are written; the ones after them are not`;
            ledger({ type: x.type, why, what: why, capped: true });
            logLine({ event: 'ledger-capped', type: x.type, why });
        }
    };
    const maxPending = +o.maxPending || MAX_PENDING;
    const auth = require(path.resolve(o.auth));
    const proto = PROTOCOLS[o.protocol || 'anthropic'];
    // The login: one line (a token), or what the auth module's read() makes of the file, read again for each request.
    const dynamic = !!auth.read && !!o.tokenFile;
    let token;
    try { token = o.tokenEnv ? envToken(o.tokenEnv) : dynamic ? auth.read(o.tokenFile) : readToken(o.tokenFile); } catch (e) {
        logEvent({ event: 'no-login', why: e.message });
        console.error(`proxy: the benchmark login can't be used: ${e.message}`);
        process.exit(3);
    }
    const tokenSha = auth.fingerprint ? auth.fingerprint(token) : crypto.createHash('sha256').update(token).digest('hex').slice(0, 12);
    const P = prices.load(o.prices);
    const limitUsd = +o.limitUsd;
    if (!(limitUsd >= 0)) throw new Error(`proxy: --limit-usd ${o.limitUsd} is not a number`);
    const allowed = o.tools ? o.tools.split(',') : null;
    const up = upstreamOf(o.upstream);
    const closedFile = path.join(o.control, 'closed');
    // The ledger's sum: its counted dollars, what the estimates of cut requests add (estimateUsd), the last counted prompt.
    const ledgerSum = () => prices.sumLedger(fs.readFileSync(o.ledger, 'utf8'), (m) => prices.row(P, m));
    // The requests forwarded whose ledger line isn't written yet: id -> {usd: what it reserves of the money limit,
    // cut(): write its line now (at shutdown)}.
    const flights = new Map();
    const reservedBy = (but) => { let usd = 0; for (const [k, f] of flights) if (k !== but) usd += f.usd; return usd; };
    let failedAt = null, limitWritten = false, n = 0, pending = 0;

    const refuse = (res, status, type, message) => {
        res.writeHead(status, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ type: 'error', error: { type, message: `benchmark proxy: ${message}` } }));
    };
    // Runs one request's work: whatever it throws is logged and answered (400 when nothing was sent yet), and the proxy
    // keeps serving. Nothing goes to the ledger: a crafted request must not void the turn.
    const guarded = (id, p, res, work) => {
        try { return work(); } catch (e) {
            try { logLine({ id, path: p, status: 400, why: `the proxy could not handle the request: ${e.message}` }); } catch (err) { /* no log */ }
            if (res && !res.headersSent) refuse(res, 400, 'invalid_request_error', "the request can't be read");
            else if (res) res.destroy();
        }
    };

    const server = http.createServer((req, res) => {
        const id = ++n, t0 = Date.now();
        const p = req.url.split('?')[0];
        pending++;
        res.on('close', () => { pending--; });
        if (pending > maxPending) {
            logLine({ id, method: req.method, path: p, status: 400, why: `too many requests at once (over ${maxPending})` });
            req.resume();
            return refuse(res, 400, 'invalid_request_error', `too many requests at once (more than ${maxPending}): wait for one to end`);
        }
        if (req.method !== 'POST' || !proto.modelPath(p)) {
            logLine({ id, method: req.method, path: p, status: 404, why: 'not a model endpoint' });
            req.resume();
            return refuse(res, 404, 'not_found_error', `only the model endpoints are forwarded (${req.method} ${p})`);
        }
        const chunks = [];
        let size = 0;
        req.on('data', (d) => { size += d.length; if (size <= MAX_BODY) chunks.push(d); else chunks.length = 0; });
        req.on('end', () => guarded(id, p, res, () => {
            if (size > MAX_BODY) {
                logLine({ id, path: p, status: 413, why: `body of ${size} bytes, over ${MAX_BODY}` });
                return refuse(res, 413, 'request_too_large', `the body is over ${MAX_BODY} bytes`);
            }
            const raw = Buffer.concat(chunks);
            let j;
            try { j = proto.parseBody(raw, req); } catch (e) { logLine({ id, path: p, status: 400, why: `body is not JSON (${e.message})` }); return refuse(res, 400, 'invalid_request_error', 'the body is not JSON'); }
            const shape = proto.badShape(j);
            if (shape) { logLine({ id, path: p, status: 400, why: `body: ${shape}` }); return refuse(res, 400, 'invalid_request_error', `the body can't be read: ${shape}`); }
            const count = proto.isCount(p);
            const described = proto.describe(j);
            const { maxTokens, compaction } = described;
            const effort = textOrNull(described.effort), thinkingSent = textOrNull(described.thinking);
            const capWhy = badCap(maxTokens);
            if (capWhy) { logLine({ id, path: p, status: 400, why: capWhy }); return refuse(res, 400, 'invalid_request_error', capWhy); }
            const base = { id, path: p, model: j.model || null, effort, thinking: thinkingSent, maxTokens };
            if (compaction) base.compaction = true;
            if (fs.existsSync(closedFile)) {
                const why = fs.readFileSync(closedFile, 'utf8').trim() || 'closed';
                logLine(Object.assign(base, { status: 400, why: `closed: ${why}` }));
                return refuse(res, 400, 'invalid_request_error', `the benchmark stopped requests for this turn: ${why}`);
            }
            const bad = clip(proto.refuseBody(j, allowed));
            if (bad) {
                logLine(Object.assign(base, { status: 400, why: `refused: ${bad}` }));
                boxLedger({ type: 'blocked', why: bad }); // the model's side (the header): the turn goes on as the CLI takes the 400
                return refuse(res, 400, 'invalid_request_error', `refused ${bad}: provider-side tools, MCP servers and tools off the list are off in this benchmark`);
            }
            if (o.model && j.model !== o.model) {
                logLine(Object.assign(base, { status: 400, why: `off-model: this side runs ${o.model}` }));
                boxLedger({ type: 'off-model', model: j.model || null, count });
                return refuse(res, 400, 'invalid_request_error', `this side runs ${o.model} only (asked: ${clip(j.model)})`);
            }
            const model = priceId(P, j.model);
            if (!model) {
                logLine(Object.assign(base, { status: 400, why: 'no price row' }));
                boxLedger({ type: 'infra', what: `a request for ${j.model}, which has no price row (design 7.1)` });
                return refuse(res, 400, 'invalid_request_error', `no price row for ${clip(j.model)}`);
            }
            let gone = false, heldTimer = null;
            res.on('close', () => {
                gone = true;
                // a request held for the money reservations ends with the box's hang-up, not at the next look
                if (heldTimer) { clearTimeout(heldTimer); heldTimer = null; logLine(Object.assign({}, base, { status: 499, why: 'the client left while the request was held' })); }
            });
            // The money check. Spent is the ledger's counted dollars plus its estimates. Requests sent together: while the
            // ones in flight reserve enough to reach the limit, a request is held here (no answer yet) and looked at again
            // every HOLD_POLL_MS, until they end; then it goes on, or the limit refuses it.
            const admit = (heldSince) => guarded(id, p, res, () => {
                if (gone) return logLine(Object.assign({}, base, { status: 499, why: 'the client left while the request was held' }));
                if (heldSince && fs.existsSync(closedFile)) {
                    const why = fs.readFileSync(closedFile, 'utf8').trim() || 'closed';
                    logLine(Object.assign({}, base, { status: 400, why: `closed: ${why}` }));
                    return refuse(res, 400, 'invalid_request_error', `the benchmark stopped requests for this turn: ${why}`);
                }
                let sum = null;
                if (!count) {
                    sum = ledgerSum();
                    const usd = sum.usd + sum.estimateUsd;
                    if (usd >= limitUsd) {
                        logLine(Object.assign({}, base, { status: 400, why: `limit: $${usd.toFixed(4)} of $${limitUsd}` }));
                        if (!limitWritten) { ledger({ type: 'limit', what: 'money', usd, limit: limitUsd }); limitWritten = true; }
                        return refuse(res, 400, 'invalid_request_error', `this phase's money limit is used up ($${usd.toFixed(2)} of $${limitUsd})`);
                    }
                    const held = reservedBy(id);
                    if (usd + held >= limitUsd) {
                        if (!heldSince) logLine(Object.assign({}, base, { status: 'held', why: `$${usd.toFixed(4)} spent and $${held.toFixed(4)} reserved by requests in flight, of $${limitUsd}` }));
                        heldTimer = setTimeout(() => { heldTimer = null; admit(heldSince || Date.now()); }, HOLD_POLL_MS);
                        return heldTimer;
                    }
                    if (heldSince) logLine(Object.assign({}, base, { status: 'unheld', ms: Date.now() - heldSince }));
                    if (failedAt !== null) { ledger({ type: 'retry', s: Math.round((t0 - failedAt) / 100) / 10 }); failedAt = null; }
                }
                forward(sum);
            });
            const forward = (sum) => {
                // The forwarded headers: the CLI's own, minus any login and hop-by-hop headers, plus the plan's login.
                const h = {};
                for (const [k, v] of Object.entries(req.headers)) {
                    if (['host', 'authorization', 'x-api-key', 'connection', 'keep-alive', 'proxy-authorization', 'proxy-connection', 'transfer-encoding', 'content-length', 'accept-encoding', 'te', 'upgrade'].includes(k)) continue;
                    h[k] = v;
                }
                let login = token;
                if (dynamic) {
                    try { login = auth.read(o.tokenFile); } catch (e) {
                        logLine(Object.assign(base, { status: 500, why: `the login can't be read: ${e.message}` }));
                        ledger({ type: 'infra', what: `the benchmark login can't be read: ${e.message}` });
                        return refuse(res, 500, 'api_error', "the benchmark login can't be read");
                    }
                }
                auth.apply(h, login);
                h['accept-encoding'] = 'identity';
                h['content-length'] = raw.length;
                if (!up.socketPath) h.host = up.host;
                // From here the provider may charge: the request holds a reservation (its prompt as estimated, and
                // RESERVE_OUTPUT of output, or its own cap when smaller) until its line is in the ledger.
                const lastPrompt = sum && sum.lastPrompt;
                let done = false;
                if (!count) {
                    const reserve = prices.estimate({ lastPrompt, bodyBytes: raw.length, output: Math.max(0, Math.min(base.maxTokens || prices.RESERVE_OUTPUT, prices.RESERVE_OUTPUT)) });
                    flights.set(id, { usd: prices.priceRequest(prices.row(P, model), reserve).usd, cut: () => {
                        // no answer has come yet: the prompt as estimated, no output
                        if (done) return; done = true; flights.delete(id);
                        ledger({ type: 'request', model, effort: effort || 'none', tokens: {}, partial: true, usage: 'missing', estimate: prices.estimate({ lastPrompt, bodyBytes: raw.length }) });
                    } });
                }
                let answered = false, left = false;
                const ureq = up.mod.request({ socketPath: up.socketPath, host: up.host, port: up.port, method: 'POST', path: up.base + req.url, headers: h }, (ures) => {
                    answered = true;
                    if (left) return ures.destroy();
                    const st = ures.statusCode;
                    const rh = Object.assign({}, ures.headers);
                    delete rh.connection; delete rh['transfer-encoding'];
                    res.writeHead(st, rh);
                    const isSse = /text\/event-stream/.test(ures.headers['content-type'] || '');
                    const sse = proto.sseUsage();
                    const body = [];
                    const finish = (partial) => guarded(id, p, null, () => {
                        if (done) return; done = true; flights.delete(id);
                        const ms = Date.now() - t0;
                        if (count) { logLine(Object.assign(base, { status: st, ms, count: true })); return; }
                        let errBody = null;
                        if (st !== 200) { try { errBody = JSON.parse(Buffer.concat(body).toString('utf8')); } catch (e) { /* not json */ } }
                        const sseErr = isSse ? sse.get().error : null;
                        const planLimit = (status, err) => {
                            const pl = auth.planLimit ? auth.planLimit(status, ures.headers, err) : null;
                            if (!pl) return false;
                            const reset = pl.reset_unix || null;
                            const pline = { type: 'plan-limit', status, reset: reset ? new Date(reset * 1000).toISOString() : null, reset_unix: reset, claim: pl.claim || null };
                            if (pl.hold) Object.assign(pline, { hold: true, code: pl.code || null, why: pl.why || null });
                            ledger(pline);
                            logLine(Object.assign(base, { status, ms, why: `plan window${pl.code ? ` (${pl.code})` : ''}` }));
                            return true;
                        };
                        if (st === 200) {
                            let tokens = {}, thinking = null, reported = null;
                            if (isSse) ({ tokens, thinking, model: reported } = sse.get());
                            else { try { ({ tokens, thinking, model: reported } = proto.jsonUsage(JSON.parse(Buffer.concat(body).toString('utf8')))); } catch (e) { /* no usage */ } }
                            if (proto.modelHeader && ures.headers[proto.modelHeader]) reported = ures.headers[proto.modelHeader];
                            if (sseErr && !Object.keys(tokens).some((k) => tokens[k]) && planLimit(st, sseErr)) return;
                            const line = { type: 'request', model, effort: effort || 'none', tokens };
                            if (base.thinking) line.thinkingSent = base.thinking;
                            if (thinking !== null) line.thinking = thinking;
                            if (base.maxTokens) line.maxTokens = base.maxTokens;
                            if (model !== j.model) line.modelSent = j.model;
                            if (reported) line.modelReported = reported; // the model id the response itself gives
                            if (base.compaction) line.compaction = true; // Codex's own compaction (responses.js isCompaction)
                            if (partial) line.partial = true;
                            if (!Object.keys(tokens).length) line.usage = 'missing'; // its cost is unknown (a lower bound)
                            // a stream cut short (or one with no usage that streamed output): the proxy's guess at its tokens
                            const seen = isSse ? sse.get().seen : 0;
                            if (partial || (line.usage && seen > 0)) {
                                const est = prices.estimate({ counted: tokens, lastPrompt, bodyBytes: raw.length, seenChars: seen });
                                if (Object.keys(est).some((k) => (est[k] || 0) > (tokens[k] || 0))) line.estimate = est;
                            }
                            if (sseErr) line.streamError = ((sseErr.error && sseErr.error.message) || '').slice(0, 200);
                            ledger(line);
                            const kind = sseErr && sseErr.error ? sseErr.error.code || sseErr.error.type || null : null;
                            if (sseErr && !OWN_ERRORS.has(kind)) {
                                failedAt = failedAt === null ? t0 : failedAt;
                                ledger({ type: 'upstream-error', status: st, code: kind, what: line.streamError || null });
                            }
                            if (isSse && sse.get().stop === 'max_tokens') ledger({ type: 'max-tokens', maxTokens: base.maxTokens || null, thinking });
                            if (isSse && sse.get().stop === 'refusal') ledger({ type: 'refused', why: 'the provider stopped a reply with stop_reason "refusal"' });
                            logLine(Object.assign(base, { status: st, ms, tokens, partial: !!partial }));
                            return;
                        }
                        if (planLimit(st, errBody)) return;
                        const msg = String((errBody && ((errBody.error && errBody.error.message) || (errBody.base_resp && errBody.base_resp.status_msg))) || '');
                        if (st === 429 || st === 529 || st >= 500) { failedAt = failedAt === null ? t0 : failedAt; ledger({ type: 'upstream-error', status: st }); }
                        if (st === 401 || st === 403) ledger({ type: 'infra', what: `the upstream refused the benchmark's login (${st}${msg ? `: ${msg.slice(0, 120)}` : ''})` });
                        logLine(Object.assign(base, { status: st, ms, error: msg.slice(0, CLIP) }));
                    });
                    ures.on('data', (d) => { if (isSse) sse.push(d.toString('utf8')); else body.push(d); res.write(d); });
                    ures.on('end', () => { finish(false); res.end(); }); // the ledger line first, then the reply
                    // The upstream's stream is cut (its connection lost, or closed before the reply was whole): the line of what
                    // came, an upstream error (the provider failing, not the model), and the client's reply ended at once.
                    // The reply is ended even when a line can't be written (the ledger's disk is full): the client must not wait.
                    const cutUp = (why) => guarded(id, p, null, () => {
                        if (done) return;
                        try {
                            finish(true);
                            if (!count && st === 200) {
                                failedAt = failedAt === null ? t0 : failedAt;
                                ledger({ type: 'upstream-error', status: st, code: 'stream_cut', what: why });
                            }
                        } finally {
                            if (!res.writableEnded) res.destroy();
                        }
                    });
                    ures.on('error', (e) => cutUp(`the upstream stream failed (${e.code || e.message})`));
                    ures.on('close', () => { if (!ures.complete) cutUp('the upstream stream ended before its reply was whole'); });
                    res.on('close', () => { if (!res.writableFinished) { ures.destroy(); finish(true); } });
                    if (flights.has(id)) flights.get(id).cut = () => finish(true);
                });
                // The box hangs up before the provider has answered: the request to the provider is stopped (so the proxy holds
                // nothing for a client that is gone), and what may have been charged is a `request` line with the prompt as
                // estimated, the same as a shutdown writes. After the headers the handler in the reply's callback takes over.
                res.on('close', () => {
                    if (answered || res.writableFinished) return;
                    left = true;
                    guarded(id, p, null, () => {
                        if (flights.has(id)) flights.get(id).cut(); else done = true;
                        logLine(Object.assign({}, base, { status: 499, why: 'the client left before the provider answered' }));
                    });
                    ureq.destroy();
                });
                ureq.on('error', (e) => {
                    if (left) return; // our own destroy
                    // a ledger or log that can't be written must not leave the client waiting, or stop the proxy
                    try {
                        if (!done) { done = true; flights.delete(id); }
                        if (!count) { failedAt = failedAt === null ? t0 : failedAt; ledger({ type: 'upstream-error', status: 0, what: e.code || 'connect' }); }
                        logLine(Object.assign(base, { status: 502, why: `upstream: ${e.code || e.message}` }));
                    } catch (err) { /* the reply below is the same */ } finally {
                        if (!res.headersSent) refuse(res, 502, 'api_error', `upstream unreachable (${e.code || 'error'})`);
                        else res.destroy();
                    }
                });
                ureq.end(raw);
            };
            admit(null);
        }));
    });
    try { fs.unlinkSync(o.listen); } catch (e) { /* none */ }
    // A socket that can't listen (its path too long, its folder gone or not writable) ends the proxy at once with the
    // reason in its log, exit 4: the lane then fails the turn as our side's, instead of waiting for the socket.
    server.maxConnections = +o.maxConnections || MAX_CONNECTIONS;
    // More sockets than that are dropped by the server at once; the log says so, at most once a second.
    let dropAt = 0, dropped = 0;
    server.on('drop', () => {
        dropped++;
        if (Date.now() - dropAt < 1000) return;
        dropAt = Date.now();
        logLine({ event: 'connections-dropped', why: `over ${server.maxConnections} open sockets`, count: dropped });
    });
    server.on('error', (e) => {
        if (server.listening) return;
        const long = Buffer.byteLength(o.listen) > sock.MAX ? `; ${sock.tooLong(o.listen)}` : '';
        const why = `can't listen on ${o.listen}: ${e.code || e.message}${long}`;
        logEvent({ event: 'no-listen', why });
        console.error(`proxy: ${why}`);
        process.exit(4);
    });
    server.listen(o.listen, () => {
        fs.chmodSync(o.listen, 0o600);
        logEvent({ event: 'up', upstream: up.socketPath ? 'unix socket (test)' : up.host, tokenSha256: tokenSha, limitUsd, tools: allowed });
        console.log('ready');
    });
    // A request still in flight writes its line first (what came of it, and the estimate), so no charge is lost.
    for (const s of ['SIGTERM', 'SIGINT', 'SIGHUP']) process.on(s, () => {
        for (const f of [...flights.values()]) { try { f.cut(); } catch (e) { /* the exit goes on */ } }
        server.close(); process.exit(0);
    });
}

if (require.main === module) main();
module.exports = { PROTOCOLS, MAX_BODY, MAX_DECODED, MAX_CONNECTIONS, MAX_PENDING, CLIP, OWN_ERRORS, clip, clipAll, badCap, badShape, refuseBody, tokensOf, thinkingOf, sseUsage, priceId, readToken, envToken, upstreamOf };
