'use strict';
// A fake Anthropic Messages API for the Claude lane's tests: no model, no network, no credit. It listens on a unix
// socket (the proxy's upstream in tests is unix:<socket>) and plays a script of steps, one assistant message per step:
//   { "tool": "Bash", "input": { "command": "..." } }     a tool call (any tool name the CLI has)
//   { "text": "..." }                                      a final answer (end_turn)
//   { "blocks": [ {"type":"thinking","thinking":"...","signature":"..."}, {"type":"text","text":"..."},
//                 {"type":"tool_use","name":"shell","input":{...}[,"cut":true]}, {"type":"redacted_thinking","data":"..."} ] }
//                                                          a reply of several content blocks, in order (a tool_use with
//                                                          "cut" streams half of its input, as an output cap would);
//                                                          "stopReason" sets the stop reason (default tool_use or end_turn)
//   { "status": 429, "headers": {...}, "body": {...} }     an error answer (a plan window that ran out...)
//   { "sseError": { "type": "...", "message": "..." } }    a 200 stream: message_start (with usage), then an `error` event
//   { "cutStream": true }                                  a 200 stream: message_start (with usage) and one text delta, then the
//                                                          socket is destroyed (a connection lost mid-stream)
//   any step may add "setMeter": {...} (written to the script's meterFile as JSON: a fake usage meter),
//   "delayMs": N (wait before answering), "usage": {...} (this step's token counts),
//   "window": true (a 5-hour usage window: the first time, the fake meter's window empties and the answer
//   is a 429 with error 2056; while the meter has nothing left it stays so, and the step isn't used up; once the test
//   refills the meter (meterFile "left"), the step is answered).
// script.perModel (with byCall): one count of main requests per model, so two sides on two models each play the steps.
// GET the meter path (in the code) answers the usage meter from meterFile ("left": percent left of the
// 5-hour window, 100 when unset).
// The step is chosen by the number of the fake's own tool calls already in the request (so a resumed session goes on
// where it stopped). Requests from the CLI that aren't the main loop (no tools: titles, quota checks) get a short text answer.
// "tokensPerChar": K (script level): each request's input tokens are its body's length times K (no cache), so the context grows with the conversation.
// With "logBodies": true in the script, each request's log line also has its `body` (the whole request, to read what a harness sends).
// Every request is logged to the script's log (JSON lines) WITHOUT any header value: for the login it logs only
// whether the bearer token's (or else the x-api-key's) sha256 equals the expected one (authOk), and the header names.
// `reminders` lists the first line of what the CLI adds to the model's messages: each system-role message's text, and
// each <system-reminder> inside a user message.
//
// Usage: node fake-anthropic.js SCRIPT.json SOCKET      (prints "ready" when it listens)
const fs = require('fs');
const http = require('http');
const crypto = require('crypto');

const [scriptFile, sock] = process.argv.slice(2);
const sha = (s) => crypto.createHash('sha256').update(s).digest('hex');
const script = () => JSON.parse(fs.readFileSync(scriptFile, 'utf8')); // re-read: a test may change it between legs
const log = (x) => fs.appendFileSync(script().log, JSON.stringify(Object.assign({ t: new Date().toISOString() }, x)) + '\n');
let served = 0, mainCalls = 0; // script.byCall: the step is the number of main requests so far instead
const perModel = {};
const WINDOW = Date.now() - 3600000; // the fake meter's 5-hour window began an hour ago, and stays the same window
const readMeter = (sc) => { try { return JSON.parse(fs.readFileSync(sc.meterFile, 'utf8')); } catch (e) { return {}; } };

const DEFAULT_USAGE = { input: 1000, cacheRead: 20000, cacheWrite_5m: 500, cacheWrite_1h: 0, output: 300 };

function usageBlock(u) {
    return {
        input_tokens: u.input || 0,
        cache_read_input_tokens: u.cacheRead || 0,
        cache_creation_input_tokens: (u.cacheWrite_5m || 0) + (u.cacheWrite_1h || 0),
        cache_creation: { ephemeral_5m_input_tokens: u.cacheWrite_5m || 0, ephemeral_1h_input_tokens: u.cacheWrite_1h || 0 },
        output_tokens: 1,
    };
}

// usage.thinking: the thinking tokens, counted apart as MiniMax does (output_tokens_details)
const thinkingBlock = (u) => (u.thinking ? { output_tokens_details: { thinking_tokens: u.thinking } } : {});

function message(model, step, u) {
    const id = `msg_fake_${++served}`;
    const content = step.blocks
        ? step.blocks.map((b, i) => (b.type === 'tool_use' ? Object.assign({ id: `toolu_fake_${served}_${i}`, input: {} }, b) : b))
        : step.tool
            ? [{ type: 'tool_use', id: `toolu_fake_${served}`, name: step.tool, input: step.input || {} }]
            : [{ type: 'text', text: step.text || 'ok' }];
    const stop = step.stopReason || (content.some((b) => b.type === 'tool_use') ? 'tool_use' : 'end_turn');
    return { id, type: 'message', role: 'assistant', model, content, stop_reason: stop, stop_sequence: null, usage: Object.assign(usageBlock(u), { output_tokens: u.output || 0 }, thinkingBlock(u)) };
}

function sse(res, m, u) {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', 'request-id': `req_fake_${served}` });
    const ev = (type, data) => res.write(`event: ${type}\ndata: ${JSON.stringify(Object.assign({ type }, data))}\n\n`);
    ev('message_start', { message: Object.assign({}, m, { content: [], stop_reason: null, usage: usageBlock(u) }) });
    ev('ping', {});
    m.content.forEach((c, index) => {
        if (c.type === 'tool_use') {
            ev('content_block_start', { index, content_block: { type: 'tool_use', id: c.id, name: c.name, input: {} } });
            const j = JSON.stringify(c.input);
            const half = Math.floor(j.length / 2); // two chunks, as the real stream splits it
            ev('content_block_delta', { index, delta: { type: 'input_json_delta', partial_json: j.slice(0, half) } });
            if (!c.cut) ev('content_block_delta', { index, delta: { type: 'input_json_delta', partial_json: j.slice(half) } });
        } else if (c.type === 'thinking') {
            ev('content_block_start', { index, content_block: { type: 'thinking', thinking: '' } });
            ev('content_block_delta', { index, delta: { type: 'thinking_delta', thinking: c.thinking } });
            ev('content_block_delta', { index, delta: { type: 'signature_delta', signature: c.signature || 'sig' } });
        } else if (c.type === 'redacted_thinking') {
            ev('content_block_start', { index, content_block: { type: 'redacted_thinking', data: c.data } });
        } else {
            ev('content_block_start', { index, content_block: { type: 'text', text: '' } });
            ev('content_block_delta', { index, delta: { type: 'text_delta', text: c.text } });
        }
        ev('content_block_stop', { index });
    });
    ev('message_delta', { delta: { stop_reason: m.stop_reason, stop_sequence: null }, usage: Object.assign({ output_tokens: u.output || 0 }, thinkingBlock(u)) });
    ev('message_stop', {});
    res.end();
}

const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (d) => { body += d; });
    req.on('end', async () => {
        const sc = script();
        let j = {};
        try { j = JSON.parse(body || '{}'); } catch (e) { /* not json */ }
        const auth = req.headers.authorization || '';
        const bearer = auth.startsWith('Bearer ') ? auth.slice(7) : (req.headers['x-api-key'] || '');
        const tools = (j.tools || []).map((t) => t.type && t.type !== 'custom' ? `${t.type}:${t.name}` : t.name);
        const lastUser = [...(j.messages || [])].reverse().find((x) => x.role === 'user');
        const lastText = lastUser ? (typeof lastUser.content === 'string' ? lastUser.content : (lastUser.content || []).map((b) => b.text || (b.type === 'tool_result' ? '[tool_result]' : `[${b.type}]`)).join(' ')) : '';
        const texts = (role) => (j.messages || []).filter((x) => x.role === role)
            .flatMap((x) => (typeof x.content === 'string' ? [x.content] : (x.content || []).map((b) => (b.type === 'text' ? b.text : ''))));
        const reminders = [...texts('system').map((t) => t.trim().split('\n')[0].slice(0, 100)),
            ...texts('user').flatMap((t) => [...t.matchAll(/<system-reminder>\s*([^\n]*)/g)].map((r) => r[1].slice(0, 100)))];
        const entry = {
            method: req.method, path: req.url, model: j.model || null, stream: !!j.stream, messages: (j.messages || []).length, tools,
            effort: (j.output_config && j.output_config.effort) || null, thinking: (j.thinking && j.thinking.type) || null,
            authScheme: auth ? auth.split(' ')[0] : null, authOk: !!bearer && sha(bearer) === sc.tokenSha256,
            xApiKey: 'x-api-key' in req.headers, beta: (req.headers['anthropic-beta'] || '').split(',').map((s) => s.trim()).filter(Boolean),
            headerNames: Object.keys(req.headers).sort(), lastUser: lastText.slice(0, 300), reminders,
        };
        if (sc.logBodies) { entry.body = j; entry.betaHeader = req.headers['anthropic-beta'] || null; }
        if (req.method === 'GET' && req.url.startsWith('/v1/api/openplatform/coding_plan/remains')) {
            const m = readMeter(sc), left = m.left === undefined ? 100 : m.left;
            log(Object.assign(entry, { answer: 'meter', left }));
            res.writeHead(200, { 'content-type': 'application/json' });
            return res.end(JSON.stringify({ model_remains: [{ model_name: 'general', start_time: WINDOW, end_time: WINDOW + 5 * 3600000, current_interval_remaining_percent: left,
                current_interval_status: left > 0 ? 1 : 2, current_weekly_remaining_percent: 100, current_weekly_status: 3 }], base_resp: { status_code: 0, status_msg: 'success' } }));
        }
        if (!/^\/v1\/messages(\?|$)/.test(req.url)) {
            log(Object.assign(entry, { answer: 'count_tokens or other' }));
            if (/count_tokens/.test(req.url)) { res.writeHead(200, { 'content-type': 'application/json' }); return res.end(JSON.stringify({ input_tokens: 1234 })); }
            res.writeHead(404, { 'content-type': 'application/json' }); return res.end('{"type":"error","error":{"type":"not_found_error","message":"fake: no such path"}}');
        }
        if (sc.requireAuth !== false && !entry.authOk) {
            log(Object.assign(entry, { answer: 401 }));
            res.writeHead(401, { 'content-type': 'application/json' });
            return res.end('{"type":"error","error":{"type":"authentication_error","message":"fake: bad login"}}');
        }
        const main = (j.tools || []).length > 0 && (!sc.model || j.model === sc.model);
        let step, n = null;
        if (main) {
            // Its own tool calls so far (an interrupt adds assistant messages of the CLI's own, which don't count).
            n = sc.byCall ? (sc.perModel ? perModel[j.model] || 0 : mainCalls) : (j.messages || []).filter((x) => x.role === 'assistant' && Array.isArray(x.content) && x.content.some((b) => b.type === 'tool_use' && /^toolu_fake_/.test(b.id || ''))).length;
            step = (sc.steps || [])[n] || { text: 'Done.' };
            if (step.window) {
                const m = readMeter(sc);
                if (!m.spent) { m.spent = true; m.left = 0; fs.writeFileSync(sc.meterFile, JSON.stringify(m)); }
                if ((m.left || 0) < 1) {
                    log(Object.assign(entry, { main, step: n, answer: 429, window: 'empty' }));
                    res.writeHead(429, { 'content-type': 'application/json' });
                    return res.end(JSON.stringify({ type: 'error', error: { type: 'rate_limit_error', message: 'usage limit exceeded (2056)' } }));
                }
            }
            mainCalls++;
            perModel[j.model] = (perModel[j.model] || 0) + 1;
        } else step = { text: 'ok', usage: { input: 50, output: 5 } };
        if (step.delayMs) await new Promise((r) => setTimeout(r, step.delayMs));
        if (step.setMeter && sc.meterFile) { // merged into the fake meter; fiveHourResetsInS is made absolute
            let m = {}; try { m = JSON.parse(fs.readFileSync(sc.meterFile, 'utf8')); } catch (e) { /* new */ }
            Object.assign(m, step.setMeter);
            if (m.fiveHourResetsInS !== undefined) { m.fiveHourResets = Date.now() + m.fiveHourResetsInS * 1000; delete m.fiveHourResetsInS; }
            fs.writeFileSync(sc.meterFile, JSON.stringify(m));
        }
        const u = Object.assign({}, DEFAULT_USAGE, sc.usage || {}, step.usage || {});
        // script.tokensPerChar: the request's input is the size of its body times this, so the context follows what the harness sends
        if (sc.tokensPerChar && !(step.usage && step.usage.input !== undefined)) Object.assign(u, { input: Math.round(body.length * sc.tokensPerChar), cacheRead: 0, cacheWrite_5m: 0, cacheWrite_1h: 0 });
        if (step.status) {
            log(Object.assign(entry, { main, step: n, answer: step.status }));
            res.writeHead(step.status, Object.assign({ 'content-type': 'application/json' }, step.headers || {}));
            return res.end(JSON.stringify(step.body || { type: 'error', error: { type: 'rate_limit_error', message: 'fake limit' } }));
        }
        if (step.sseError) {
            log(Object.assign(entry, { main, step: n, answer: 200, sent: 'sse error' }));
            res.writeHead(200, { 'content-type': 'text/event-stream' });
            res.write(`event: message_start\ndata: ${JSON.stringify({ type: 'message_start', message: { id: `msg_fake_${++served}`, model: j.model, usage: usageBlock(u) } })}\n\n`);
            res.write(`event: error\ndata: ${JSON.stringify({ type: 'error', error: step.sseError })}\n\n`);
            return res.end();
        }
        if (step.cutStream) {
            log(Object.assign(entry, { main, step: n, answer: 200, sent: 'cut stream' }));
            res.writeHead(200, { 'content-type': 'text/event-stream' });
            res.write(`event: message_start\ndata: ${JSON.stringify({ type: 'message_start', message: { id: `msg_fake_${++served}`, model: j.model, usage: usageBlock(u) } })}\n\n`);
            res.write(`event: content_block_delta\ndata: ${JSON.stringify({ type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: 'x'.repeat(400) } })}\n\n`);
            return setTimeout(() => res.socket.destroy(), 100);
        }
        const m = message(j.model, step, u);
        log(Object.assign(entry, { main, step: n, answer: 200, usage: u, sent: step.tool ? `tool:${step.tool}` : step.blocks ? 'blocks' : 'text' }));
        if (j.stream) sse(res, m, u);
        else { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(m)); }
    });
});
try { fs.unlinkSync(sock); } catch (e) { /* none */ }
server.listen(sock, () => console.log('ready'));
for (const s of ['SIGTERM', 'SIGINT']) process.on(s, () => { server.close(); process.exit(0); });
