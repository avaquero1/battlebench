'use strict';
// A fake OpenAI Responses API for the Codex lanes' tests: no model, no network, no credit. It listens on a unix socket
// (the proxy's upstream in tests is unix:<socket>) or, when the second argument is a number, on that port of 127.0.0.1
// (to look at what Codex sends). It plays a script of steps, one response per step, the way fake-anthropic.js does:
//   { "tool": "Bash", "input": { "command": "..." } }   Codex's `exec` tool (code mode) running one shell command
//   { "patch": "*** Begin Patch\n..." }                  `exec` running apply_patch with that patch
//   { "js": "..." }                                      `exec` with this JavaScript as it is
//   { "text": "..." }                                    a final answer
//   { "status": 429, "headers": {...}, "body": {...} }   an error answer
//   { "failed": { "code": "...", "message": "..." } }    a 200 stream that ends in response.failed (an error inside a stream)
//   { "cut": true }                                      a 200 stream that sends output and then nothing: no usage ever
//   any step may add "delayMs", "usage": {...}, "reasoning": N (reasoning tokens), "model": "…" (the model the response
//   reports), "window": true (a plan's usage window: the first time, the fake meter's window empties and the answer is
//   the 429 the ChatGPT backend gives, `usage_limit_reached`; while the meter has nothing left it stays so, and the
//   step isn't used up; once the test refills the meter (meterFile "left"), the step is answered).
// script.byCall (with perModel): the step is the number of main requests so far (one count per model).
// GET <script.meterPath || /backend-api/wham/usage> answers the plan's meter from meterFile ("left": percent left of the
// 5-hour window, 100 when unset; "weekLeft").
// Every request is logged (JSON lines) WITHOUT any header value: for the login it logs only whether the bearer token's
// sha256 equals the expected one (authOk), whether the account id header is the expected one (accountOk), and the
// header names. `secretInBody` says whether the request body held script.secretNeedles (any of them): what the model
// has seen is in the body, so a login inside the box would show up there.
//
// Usage: node fake-responses.js SCRIPT.json SOCKET|PORT      (prints "ready" when it listens)
const fs = require('fs');
const http = require('http');
const crypto = require('crypto');

const [scriptFile, where] = process.argv.slice(2);
const sha = (s) => crypto.createHash('sha256').update(s).digest('hex');
const script = () => JSON.parse(fs.readFileSync(scriptFile, 'utf8')); // re-read: a test may change it between legs
const log = (x) => fs.appendFileSync(script().log, JSON.stringify(Object.assign({ t: new Date().toISOString() }, x)) + '\n');
let served = 0, mainCalls = 0;
const perModel = {};
const WINDOW = Date.now() - 3600000; // the fake meter's 5-hour window began an hour ago, and stays the same window
const readMeter = (sc) => { try { return JSON.parse(fs.readFileSync(sc.meterFile, 'utf8')); } catch (e) { return {}; } };

const DEFAULT_USAGE = { input: 1000, cacheRead: 20000, output: 300 };

/** Codex's usage block: input_tokens counts the cached tokens too. */
function usageBlock(u, reasoning) {
    return {
        input_tokens: (u.input || 0) + (u.cacheRead || 0) + (u.cacheWrite || 0),
        input_tokens_details: Object.assign({ cached_tokens: u.cacheRead || 0 }, u.cacheWrite ? { cache_write_tokens: u.cacheWrite } : {}),
        output_tokens: u.output || 0,
        output_tokens_details: { reasoning_tokens: reasoning || 0 },
        total_tokens: (u.input || 0) + (u.cacheRead || 0) + (u.output || 0),
    };
}

const q = (s) => JSON.stringify(s);
/** The JavaScript `exec` runs for a step. */
function jsOf(step) {
    if (step.js) return step.js;
    if (step.patch) return `await tools.apply_patch(${q(step.patch)}); text("patched");`;
    return `const r = await tools.exec_command({ cmd: ${q(step.input && step.input.command || 'true')}, yield_time_ms: 60000, max_output_tokens: 4000 }); text(r.output);`;
}

function outputItem(step) {
    if (step.tool || step.patch || step.js) return { type: 'custom_tool_call', call_id: `call_fake_${served}`, name: 'exec', input: jsOf(step), status: 'completed' };
    return { type: 'message', id: `msg_fake_${served}`, role: 'assistant', status: 'completed', content: [{ type: 'output_text', text: step.text || 'ok', annotations: [] }] };
}

function sse(res, model, reportModel, step, u) {
    const id = `resp_fake_${++served}`;
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', 'openai-model': reportModel, 'x-request-id': `req_fake_${served}` });
    const ev = (type, data) => res.write(`event: ${type}\ndata: ${JSON.stringify(Object.assign({ type }, data))}\n\n`);
    const item = outputItem(step);
    ev('response.created', { response: { id, object: 'response', model: reportModel, status: 'in_progress' } });
    ev('response.in_progress', { response: { id, object: 'response', model: reportModel, status: 'in_progress' } });
    ev('response.output_item.added', { output_index: 0, item: Object.assign({}, item, item.type === 'message' ? { content: [] } : { input: '' }) });
    if (item.type === 'message') ev('response.output_text.delta', { output_index: 0, item_id: item.id, content_index: 0, delta: item.content[0].text });
    ev('response.output_item.done', { output_index: 0, item });
    ev('response.completed', { response: { id, object: 'response', model: reportModel, status: 'completed', usage: usageBlock(u, step.reasoning) } });
    res.end();
}

/** The names of the tools in a request: the top-level tools and those in `additional_tools` items, nested in namespaces. */
function toolNames(j) {
    const out = [];
    const walk = (ts, prefix) => { for (const t of ts || []) { if (t.tools) walk(t.tools, `${prefix}${t.name}.`); else out.push(`${prefix}${t.type}:${t.name || ''}`); } };
    walk(j.tools, '');
    for (const i of j.input || []) if (i.type === 'additional_tools') walk(i.tools, '');
    return out;
}

const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (d) => chunks.push(d));
    req.on('end', async () => {
        const sc = script();
        const body = Buffer.concat(chunks).toString('latin1');
        let j = {};
        try { j = JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}'); } catch (e) { /* not json */ }
        const auth = req.headers.authorization || '';
        const bearer = auth.startsWith('Bearer ') ? auth.slice(7) : '';
        const p = req.url.split('?')[0];
        const entry = {
            method: req.method, path: req.url, model: j.model || null, stream: !!j.stream, tools: toolNames(j), inputItems: (j.input || []).length,
            effort: (j.reasoning && j.reasoning.effort) || null, store: j.store === undefined ? null : j.store,
            authScheme: auth ? auth.split(' ')[0] : null, authOk: !!bearer && sha(bearer) === sc.tokenSha256,
            accountOk: sc.accountId ? req.headers['chatgpt-account-id'] === sc.accountId : null, apiKeyHeader: 'x-api-key' in req.headers,
            headerNames: Object.keys(req.headers).sort(),
            instructions: (j.input || []).filter((x) => x.role === 'developer' || x.role === 'system').map((x) => (x.content || []).map((c) => c.text || '').join('').trim().slice(0, 60)),
            bytes: body.length,
            secretInBody: (sc.secretNeedles || []).some((n) => body.includes(n)),
        };
        if (req.method === 'GET' && p === (sc.meterPath || '/backend-api/wham/usage')) {
            const m = readMeter(sc), left = m.left === undefined ? 100 : m.left, week = m.weekLeft === undefined ? 100 : m.weekLeft;
            log(Object.assign(entry, { answer: 'meter', left }));
            if (!entry.authOk) { res.writeHead(401, { 'content-type': 'application/json' }); return res.end('{"detail":"fake: bad login"}'); }
            res.writeHead(200, { 'content-type': 'application/json' });
            const win = (used, seconds, endMs) => ({ used_percent: used, limit_window_seconds: seconds, reset_after_seconds: Math.max(0, Math.round((endMs - Date.now()) / 1000)), reset_at: Math.round(endMs / 1000) });
            return res.end(JSON.stringify({ plan_type: 'plus', rate_limit: { allowed: left > 0, limit_reached: left <= 0,
                primary_window: win(100 - left, 5 * 3600, WINDOW + 5 * 3600000), secondary_window: win(100 - week, 7 * 86400, WINDOW + 7 * 86400000) },
                credits: { has_credits: false, unlimited: false, balance: null } }));
        }
        if (req.method !== 'POST' || !/\/responses$/.test(p)) {
            log(Object.assign(entry, { answer: 404 }));
            res.writeHead(404, { 'content-type': 'application/json' });
            return res.end('{"error":{"message":"fake: no such path"}}');
        }
        if (sc.requireAuth !== false && !(entry.authOk && entry.accountOk !== false)) {
            log(Object.assign(entry, { answer: 401 }));
            res.writeHead(401, { 'content-type': 'application/json' });
            return res.end('{"error":{"message":"fake: bad login","type":"invalid_request_error"}}');
        }
        const main = entry.tools.length > 0 && (!sc.model || j.model === sc.model);
        let step, n = null;
        if (main) {
            n = sc.byCall ? (sc.perModel ? perModel[j.model] || 0 : mainCalls) : (j.input || []).filter((x) => x.type === 'custom_tool_call' && /^call_fake_/.test(x.call_id || '')).length;
            step = (sc.steps || [])[n] || { text: 'Done.' };
            if (step.window) {
                const m = readMeter(sc);
                if (!m.spent) { m.spent = true; m.left = 0; fs.writeFileSync(sc.meterFile, JSON.stringify(m)); }
                if ((m.left || 0) < 1) {
                    log(Object.assign(entry, { main, step: n, answer: 429, window: 'empty' }));
                    res.writeHead(429, { 'content-type': 'application/json' });
                    return res.end(JSON.stringify({ error: { type: 'usage_limit_reached', message: 'The usage limit has been reached', plan_type: 'plus', resets_at: Math.round((WINDOW + 5 * 3600000) / 1000), resets_in_seconds: 3600 } }));
                }
            }
            mainCalls++;
            perModel[j.model] = (perModel[j.model] || 0) + 1;
        } else step = { text: 'ok', usage: { input: 50, cacheRead: 0, output: 5 } };
        if (step.delayMs) await new Promise((r) => setTimeout(r, step.delayMs));
        const u = Object.assign({}, DEFAULT_USAGE, sc.usage || {}, step.usage || {});
        if (step.status) {
            log(Object.assign(entry, { main, step: n, answer: step.status }));
            res.writeHead(step.status, Object.assign({ 'content-type': 'application/json' }, step.headers || {}));
            return res.end(JSON.stringify(step.body || { error: { type: 'rate_limit', message: 'fake limit' } }));
        }
        if (step.failed) {
            log(Object.assign(entry, { main, step: n, answer: 200, sent: 'response.failed' }));
            res.writeHead(200, { 'content-type': 'text/event-stream', 'openai-model': step.model || j.model });
            const id = `resp_fake_${++served}`;
            res.write(`event: response.created\ndata: ${JSON.stringify({ type: 'response.created', response: { id, model: j.model, status: 'in_progress' } })}\n\n`);
            res.write(`event: response.failed\ndata: ${JSON.stringify({ type: 'response.failed', response: { id, model: j.model, status: 'failed', error: step.failed } })}\n\n`);
            return res.end();
        }
        if (step.cut) {
            log(Object.assign(entry, { main, step: n, answer: 200, sent: 'cut' }));
            res.writeHead(200, { 'content-type': 'text/event-stream', 'openai-model': j.model });
            res.write(`event: response.created\ndata: ${JSON.stringify({ type: 'response.created', response: { id: `resp_fake_${++served}`, model: j.model, status: 'in_progress' } })}\n\n`);
            res.write(`event: response.output_text.delta\ndata: ${JSON.stringify({ type: 'response.output_text.delta', delta: 'x'.repeat(20000) })}\n\n`);
            return; // the client ends it
        }
        log(Object.assign(entry, { main, step: n, answer: 200, usage: u, sent: step.tool ? `tool:${step.tool}` : step.patch ? 'patch' : step.js ? 'js' : 'text' }));
        sse(res, j.model, step.model || sc.reportModel || j.model, step, u);
    });
});
if (/^\d+$/.test(where || '')) server.listen(+where, '127.0.0.1', () => console.log('ready'));
else {
    try { fs.unlinkSync(where); } catch (e) { /* none */ }
    server.listen(where, () => console.log('ready'));
}
for (const s of ['SIGTERM', 'SIGINT']) process.on(s, () => { server.close(); process.exit(0); });
