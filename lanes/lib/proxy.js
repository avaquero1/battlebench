'use strict';
// The lanes' proxy (design 4.2), shared by every lane that runs a CLI against an HTTP model API. Copied from Screeps
// Bench's lane and made generic: how the login goes on a request is the lane's own module (--auth FILE), so this file
// knows no login scheme. One per turn, outside the model's box. The box's CLI reaches only this proxy's unix socket
// (through box/bridge.js), and the proxy forwards to the upstream with the lane's login. What it does:
//   - Login: reads the secret once, from a file (--token-file: mode 600, owned by this user) or from an environment
//     variable (--token-env NAME, then removed from this process's environment). It is never logged; only the first
//     12 hex of its sha256 are recorded. The auth module puts it on every forwarded request; whatever login the box's
//     CLI sent is dropped first. The secret never enters the box.
//   - Forwards only POST /v1/messages and /v1/messages/count_tokens. Everything else gets 404 (logged).
//   - Refuses provider-side tools (any tool with a `type` other than "custom": web search, web fetch, code execution…),
//     MCP servers and containers, and any client tool that isn't on the lane's list. That is our configuration failing,
//     so it also writes an `infra` line (the turn is void).
//   - Refuses requests for a model with no price row and, past the phase's money limit (the ledger priced with the price
//     file >= --limit-usd), every request: a `limit` line.
//   - Refuses every request while control/closed exists (the runner ended the turn): its text is the reason.
//   - Counts each response's tokens (the stream's message_start and message_delta usage, or a JSON body's usage) and
//     appends a `request` line to the lane's ledger: the runner prices it (src/prices.rs; prices.js here is the same).
//   - A 429/5xx/529 or a failed connection writes an `upstream-error` line; the time until the next request is a
//     `retry` line. When the auth module says an error is the plan's usage window (planLimit), it is a `plan-limit`
//     line instead: the runner pauses the turn.
//
// The auth module exports `apply(headers, secret)` (sets the login headers on a request whose login headers were
// removed) and optionally `planLimit(status, headers)` (null, or {reset_unix, claim}).
//
// Usage: node proxy.js --listen SOCK --upstream https://…|unix:/path --auth AUTH.js (--token-file F | --token-env NAME)
//          --ledger F --limit-usd N --prices prices.json --control DIR --log F [--tools Bash,Read,...]
const fs = require('fs');
const http = require('http');
const https = require('https');
const crypto = require('crypto');
const path = require('path');
const prices = require('./prices');
const sock = require('./sock');

function args(argv) {
    const o = {};
    while (argv.length) { const k = argv.shift(); if (!k.startsWith('--')) throw new Error(`proxy: unknown argument ${k}`); o[k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = argv.shift(); }
    for (const k of ['listen', 'upstream', 'auth', 'ledger', 'limitUsd', 'prices', 'control', 'log']) if (!o[k]) throw new Error(`proxy: need --${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`);
    if (!o.tokenFile === !o.tokenEnv) throw new Error('proxy: need --token-file or --token-env (one of them)');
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
    const st = fs.lstatSync(file);
    if (!st.isFile()) throw new Error(`${file} is not a regular file`);
    if (st.uid !== process.getuid()) throw new Error(`${file} is not owned by this user`);
    if (st.mode & 0o077) throw new Error(`${file} is readable by others (mode ${(st.mode & 0o777).toString(8)}): chmod 600 it`);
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

/** Reads an SSE stream chunk by chunk and keeps the usage it carries. */
function sseUsage() {
    let buf = '', tokens = {}, stop = null, model = null;
    return {
        push(chunk) {
            buf += chunk;
            let i;
            while ((i = buf.indexOf('\n')) >= 0) {
                const line = buf.slice(0, i).replace(/\r$/, ''); buf = buf.slice(i + 1);
                if (!line.startsWith('data:')) continue;
                let e; try { e = JSON.parse(line.slice(5).trim()); } catch (err) { continue; }
                if (e.type === 'message_start' && e.message) { tokens = tokensOf(e.message.usage, tokens); model = e.message.model || model; }
                else if (e.type === 'message_delta') { tokens = tokensOf(e.usage, tokens); if (e.delta && e.delta.stop_reason) stop = e.delta.stop_reason; }
            }
        },
        get: () => ({ tokens, stop, model }),
    };
}

function main() {
    const o = args(process.argv.slice(2));
    const iso = () => new Date().toISOString();
    const logLine = (x) => fs.appendFileSync(o.log, JSON.stringify(Object.assign({ t: iso() }, x)) + '\n');
    const ledger = (x) => fs.appendFileSync(o.ledger, JSON.stringify(Object.assign({ t: iso() }, x)) + '\n');
    let token;
    try { token = o.tokenEnv ? envToken(o.tokenEnv) : readToken(o.tokenFile); } catch (e) {
        logLine({ event: 'no-login', why: e.message });
        console.error(`proxy: the benchmark login can't be used: ${e.message}`);
        process.exit(3);
    }
    const auth = require(path.resolve(o.auth));
    const tokenSha = crypto.createHash('sha256').update(token).digest('hex').slice(0, 12);
    const P = prices.load(o.prices);
    const limitUsd = +o.limitUsd;
    if (!(limitUsd >= 0)) throw new Error(`proxy: --limit-usd ${o.limitUsd} is not a number`);
    const allowed = o.tools ? o.tools.split(',') : null;
    const up = o.upstream.startsWith('unix:') ? { socketPath: o.upstream.slice(5), mod: http, host: 'localhost' } : (() => {
        const u = new URL(o.upstream); return { mod: u.protocol === 'https:' ? https : http, host: u.hostname, port: u.port || undefined };
    })();
    const closedFile = path.join(o.control, 'closed');
    const spent = () => prices.sumLedger(fs.readFileSync(o.ledger, 'utf8'), (m) => prices.row(P, m)).usd;
    let failedAt = null, limitWritten = false, n = 0;

    const refuse = (res, status, type, message) => {
        res.writeHead(status, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ type: 'error', error: { type, message: `benchmark proxy: ${message}` } }));
    };

    const server = http.createServer((req, res) => {
        const id = ++n, t0 = Date.now();
        const p = req.url.split('?')[0];
        if (req.method !== 'POST' || !(p === '/v1/messages' || p === '/v1/messages/count_tokens')) {
            logLine({ id, method: req.method, path: p, status: 404, why: 'not a model endpoint' });
            req.resume();
            return refuse(res, 404, 'not_found_error', `only the model endpoints are forwarded (${req.method} ${p})`);
        }
        const chunks = [];
        req.on('data', (d) => chunks.push(d));
        req.on('end', () => {
            const raw = Buffer.concat(chunks);
            let j;
            try { j = JSON.parse(raw.toString('utf8')); } catch (e) { logLine({ id, path: p, status: 400, why: 'body is not JSON' }); return refuse(res, 400, 'invalid_request_error', 'the body is not JSON'); }
            const count = p.endsWith('count_tokens');
            const effort = (j.output_config && j.output_config.effort) || null;
            const base = { id, path: p, model: j.model || null, effort, thinking: (j.thinking && j.thinking.type) || null };
            if (fs.existsSync(closedFile)) {
                const why = fs.readFileSync(closedFile, 'utf8').trim() || 'closed';
                logLine(Object.assign(base, { status: 400, why: `closed: ${why}` }));
                return refuse(res, 400, 'invalid_request_error', `the benchmark stopped requests for this turn: ${why}`);
            }
            const bad = refuseBody(j, allowed);
            if (bad) {
                logLine(Object.assign(base, { status: 400, why: `refused: ${bad}` }));
                ledger({ type: 'blocked', why: bad });
                ledger({ type: 'infra', what: `the proxy refused ${bad}: the lane's tool settings let it through` });
                return refuse(res, 400, 'invalid_request_error', `refused ${bad}: provider-side tools, MCP servers and tools off the list are off in this benchmark`);
            }
            const model = priceId(P, j.model);
            if (!model) {
                logLine(Object.assign(base, { status: 400, why: 'no price row' }));
                ledger({ type: 'infra', what: `a request for ${j.model}, which has no price row (design 7.1)` });
                return refuse(res, 400, 'invalid_request_error', `no price row for ${j.model}`);
            }
            if (!count) {
                const usd = spent();
                if (usd >= limitUsd) {
                    logLine(Object.assign(base, { status: 400, why: `limit: $${usd.toFixed(4)} of $${limitUsd}` }));
                    if (!limitWritten) { ledger({ type: 'limit', what: 'money', usd, limit: limitUsd }); limitWritten = true; }
                    return refuse(res, 400, 'invalid_request_error', `this phase's money limit is used up ($${usd.toFixed(2)} of $${limitUsd})`);
                }
                if (failedAt !== null) { ledger({ type: 'retry', s: Math.round((t0 - failedAt) / 100) / 10 }); failedAt = null; }
            }
            // The forwarded headers: the CLI's own, minus any login and hop-by-hop headers, plus the plan's login.
            const h = {};
            for (const [k, v] of Object.entries(req.headers)) {
                if (['host', 'authorization', 'x-api-key', 'connection', 'keep-alive', 'proxy-authorization', 'proxy-connection', 'transfer-encoding', 'content-length', 'accept-encoding', 'te', 'upgrade'].includes(k)) continue;
                h[k] = v;
            }
            auth.apply(h, token);
            h['accept-encoding'] = 'identity';
            h['content-length'] = raw.length;
            if (!up.socketPath) h.host = up.host;
            const ureq = up.mod.request({ socketPath: up.socketPath, host: up.host, port: up.port, method: 'POST', path: req.url, headers: h }, (ures) => {
                const st = ures.statusCode;
                const rh = Object.assign({}, ures.headers);
                delete rh.connection; delete rh['transfer-encoding'];
                res.writeHead(st, rh);
                const isSse = /text\/event-stream/.test(ures.headers['content-type'] || '');
                const sse = sseUsage();
                const body = [];
                let done = false;
                const finish = (partial) => {
                    if (done) return; done = true;
                    const ms = Date.now() - t0;
                    if (count) { logLine(Object.assign(base, { status: st, ms, count: true })); return; }
                    if (st === 200) {
                        let tokens = {};
                        if (isSse) tokens = sse.get().tokens;
                        else { try { tokens = tokensOf(JSON.parse(Buffer.concat(body).toString('utf8')).usage); } catch (e) { /* no usage */ } }
                        const line = { type: 'request', model, effort: effort || 'none', tokens };
                        if (model !== j.model) line.modelSent = j.model;
                        if (partial) line.partial = true;
                        ledger(line);
                        if (isSse && sse.get().stop === 'refusal') ledger({ type: 'refused', why: 'the provider stopped a reply with stop_reason "refusal"' });
                        logLine(Object.assign(base, { status: st, ms, tokens, partial: !!partial }));
                        return;
                    }
                    const pl = auth.planLimit ? auth.planLimit(st, ures.headers) : null;
                    if (pl) {
                        const reset = pl.reset_unix || null;
                        ledger({ type: 'plan-limit', status: st, reset: reset ? new Date(reset * 1000).toISOString() : null, reset_unix: reset, claim: pl.claim || null });
                        logLine(Object.assign(base, { status: st, ms, why: 'plan window' }));
                        return;
                    }
                    if (st === 429 || st === 529 || st >= 500) { failedAt = failedAt === null ? t0 : failedAt; ledger({ type: 'upstream-error', status: st }); }
                    let msg = '';
                    try { const e = JSON.parse(Buffer.concat(body).toString('utf8')); msg = (e.error && e.error.message) || ''; } catch (e) { /* not json */ }
                    logLine(Object.assign(base, { status: st, ms, error: msg.slice(0, 300) }));
                };
                ures.on('data', (d) => { if (isSse) sse.push(d.toString('utf8')); else body.push(d); res.write(d); });
                ures.on('end', () => { finish(false); res.end(); }); // the ledger line first, then the reply
                ures.on('error', () => finish(true));
                res.on('close', () => { if (!res.writableFinished) { ures.destroy(); finish(true); } });
            });
            ureq.on('error', (e) => {
                if (!count) { failedAt = failedAt === null ? t0 : failedAt; ledger({ type: 'upstream-error', status: 0, what: e.code || 'connect' }); }
                logLine(Object.assign(base, { status: 502, why: `upstream: ${e.code || e.message}` }));
                if (!res.headersSent) refuse(res, 502, 'api_error', `upstream unreachable (${e.code || 'error'})`);
                else res.destroy();
            });
            ureq.end(raw);
        });
    });
    try { fs.unlinkSync(o.listen); } catch (e) { /* none */ }
    // A socket that can't listen (its path too long, its folder gone or not writable) ends the proxy at once with the
    // reason in its log, exit 4: the lane then fails the turn as our side's, instead of waiting for the socket.
    server.on('error', (e) => {
        if (server.listening) return;
        const long = Buffer.byteLength(o.listen) > sock.MAX ? `; ${sock.tooLong(o.listen)}` : '';
        const why = `can't listen on ${o.listen}: ${e.code || e.message}${long}`;
        logLine({ event: 'no-listen', why });
        console.error(`proxy: ${why}`);
        process.exit(4);
    });
    server.listen(o.listen, () => {
        fs.chmodSync(o.listen, 0o600);
        logLine({ event: 'up', upstream: up.socketPath ? 'unix socket (test)' : up.host, tokenSha256: tokenSha, limitUsd, tools: allowed });
        console.log('ready');
    });
    for (const s of ['SIGTERM', 'SIGINT', 'SIGHUP']) process.on(s, () => { server.close(); process.exit(0); });
}

if (require.main === module) main();
module.exports = { refuseBody, tokensOf, sseUsage, priceId, readToken, envToken };
