'use strict';
// bbn, the Battle Bench neutral harness (the neutral harness design). One Node program that
// runs inside the model's box, the same box as Claude Code's lane. It keeps the conversation itself, asks the model through
// the lane's proxy (the box's only way out, by the bridge on 127.0.0.1), and runs the model's tool calls as plain
// processes in /work. One run is one turn: the build, a break, or a retry of the load check.
//   1. Load the session if BB_RESUME=1 (the lane put it in the box), and add the turn's prompt (stdin) as a user message.
//   2. Ask. 3. Run the tool calls of the reply one after the other. 4. Repeat, until the turn ends (how: design 1.4).
// What it prints (stdout, JSON lines; the lane reads them):
//   {"type":"tool_use","name":"Bash","input":{...}[, "is_error":true]}   one per tool call, when it is done (lanes/README.md)
//   {"type":"bbn","event":"message","i":N,"message":{...}}               message N of the session, which the lane keeps
//   {"type":"bbn","event":"request","n":N,"context":T,"chars":C}        after each answered request: its context in tokens (the provider's
//                                                                       count; "estimated":true when the stream had none) and the
//                                                                       conversation's size in characters; the lane keeps the last one
//   {"type":"bbn","event":"trim","before":T,"after":T,...}              the trim ran (design 5.1; trim.js): the lane writes the ledger's `trim` line
//   {"type":"bbn","event":"start" | "retry" | "note" | "turn-end", ...}  the harness's own events
// The session lives outside the box (the lane builds it from the message lines); the file the lane puts in the box
// (BB_BBN_SESSION) is read once, here, at the start.
// Exit: 0 when the turn ended (any way in design 1.4), 75 when our side failed (the provider kept failing, the login was
// refused, the session can't be read), 70 on a bug in the harness.
// Environment (the lane sets it; none of it is secret): BB_BBN_CONTEXT ("TOKENS:CHARS", on a resume: the last request of the
// turn before, so the trim sees it), BB_MODEL, BB_EFFORT (the provider's own level), BB_BBN_PROTOCOL (anthropic,
// the default, or responses), BB_BBN_CACHE_KEY (responses only: the side's prompt_cache_key, made by the lane), BB_RESUME, BB_BBN_BASE (the proxy: http://127.0.0.1:PORT
// or unix:PATH), BB_BBN_SESSION (default /home/model/.bbn/session.json), BB_BBN_WORK (default /work), BB_BBN_RETRY_S (the
// first retry's wait, default 2). The prompt is on stdin.
const fs = require('fs');
const { Anthropic } = require('./anthropic');
const { Responses } = require('./responses');
const { Tools } = require('./tools');
const { SYSTEM, NUDGE, CONTINUE, NOT_RUN, ENDED, CAPS } = require('./texts');
const { trim, sizeOf } = require('./trim');
const version = require('./version');

const E = process.env;
const ADAPTERS = { anthropic: Anthropic, responses: Responses }; // the provider's protocol (lane.json "protocol"): one adapter each
const emit = (o) => process.stdout.write(`${JSON.stringify(o)}\n`);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** The session file's messages, or null when there is no session. Throws when the file is there and unreadable. */
function loadSession(file) {
    let raw;
    try { raw = fs.readFileSync(file, 'utf8'); } catch (e) { return null; }
    const j = JSON.parse(raw);
    if (!j || j.format !== 'bbn-session/1' || !Array.isArray(j.messages)) throw new Error('not a session of this harness');
    return j.messages;
}

/** A tool_use of the last assistant message that has no result gets one (a turn that was cut before the tool ran). */
function repair(messages) {
    const last = messages[messages.length - 1];
    if (!last || last.role !== 'assistant' || !Array.isArray(last.content)) return null;
    const calls = last.content.filter((b) => b.type === 'tool_use');
    if (!calls.length) return null;
    return { role: 'user', content: calls.map((c) => ({ type: 'tool_result', tool_use_id: c.id, content: NOT_RUN, is_error: true })) };
}

async function turn(o) {
    const { tools, api, prompt } = o;
    const messages = o.messages;
    let stopping = false, requests = 0;
    let last = o.last || null; // the last answered request: { context (tokens), chars }
    const append = (m) => { messages.push(m); emit({ type: 'bbn', event: 'message', i: messages.length - 1, message: m }); };
    o.onInterrupt = () => {
        if (stopping) return;
        stopping = true;
        tools.interrupt(CAPS.interruptGraceS);
        setTimeout(() => api.abort(), CAPS.interruptGraceS * 1000).unref();
    };

    const fix = repair(messages);
    if (fix) append(fix);
    append({ role: 'user', content: prompt });

    // The provider failing (429, 5xx, no connection): up to CAPS.retries retries, 2, 4, 8, 16, 32 s apart; one more failure
    // in a row and the turn ends as our side's.
    const ask = async () => {
        const base = (+E.BB_BBN_RETRY_S || CAPS.retryBaseS) * 1000;
        for (let tries = 0; ; tries++) {
            if (stopping) return { kind: 'aborted' };
            requests++;
            const chars = sizeOf(messages);
            const r = await api.request(messages);
            if (r.kind === 'ok') {
                // the context of this request: the provider's count; a stream with none gets an estimate from the last known size
                const estimated = !Number.isFinite(r.context);
                const context = estimated ? Math.round(last && last.chars > 0 ? last.context * chars / last.chars : chars / 3.5) : r.context;
                last = { context, chars };
                emit(Object.assign({ type: 'bbn', event: 'request', n: requests, context, chars }, estimated ? { estimated: true } : {}));
            }
            if (r.kind !== 'retry') return r;
            emit({ type: 'bbn', event: 'retry', status: r.status, why: r.why, tries: tries + 1 });
            if (tries >= CAPS.retries) return { kind: 'failed', status: r.status, why: r.why };
            const wait = base * 2 ** tries;
            for (let t = 0; t < wait && !stopping; t += 100) await sleep(Math.min(100, wait - t));
        }
    };

    let noTool = 0, ended = null, code = 0;
    while (!ended) {
        if (stopping) { ended = 'cut'; break; }
        // the trim (design 5.1): before a request, when the last one's context passed the line. A cut result is a changed
        // message: the lane keeps the session from these lines, so it has the stubs too.
        const cut = trim(messages, last);
        if (cut) {
            for (const i of cut.changed) emit({ type: 'bbn', event: 'message', i, message: messages[i] });
            emit({ type: 'bbn', event: 'trim', before: cut.before, after: cut.after, reached: cut.reached, results: cut.results, chars: cut.chars });
        }
        const r = await ask();
        if (stopping && r.kind !== 'ok') { ended = 'cut'; break; }
        if (r.kind === 'aborted') { ended = 'cut'; break; }
        if (r.kind === 'failed') { ended = 'infra'; code = 75; emit({ type: 'bbn', event: 'note', what: `the provider kept failing (${r.status}: ${r.why})` }); break; }
        if (r.kind === 'login') { ended = 'infra'; code = 75; emit({ type: 'bbn', event: 'note', what: `the proxy answered ${r.status}: ${r.why}` }); break; }
        if (r.kind !== 'ok') { ended = r.kind === 'refused' ? 'request-refused' : r.kind; emit({ type: 'bbn', event: 'note', what: `the proxy refused the request (${r.status}: ${r.why})` }); break; }
        if (r.content.length) append({ role: 'assistant', content: r.content });
        const calls = r.content.filter((b) => b.type === 'tool_use');
        if (r.stopReason === 'refusal') { ended = 'refusal'; break; }
        if (!calls.length) {
            if (stopping) { ended = 'cut'; break; }
            if (r.stopReason === 'max_tokens') { append({ role: 'user', content: CONTINUE }); continue; }
            if (++noTool >= 2) { ended = 'no-tool-reply'; break; }
            append({ role: 'user', content: NUDGE });
            continue;
        }
        noTool = 0;
        const results = [];
        let over = false; // end_turn was called, or the turn was cut: the calls after it are not run
        for (const c of calls) {
            if (over || stopping) { results.push({ type: 'tool_result', tool_use_id: c.id, content: NOT_RUN, is_error: true }); continue; }
            if (c.name === 'end_turn') { over = true; ended = 'end_turn'; results.push({ type: 'tool_result', tool_use_id: c.id, content: ENDED }); continue; }
            const log = tools.logLine(c.name, c.input);
            const t = await tools.run(c.name, c.input);
            // `t`: when the call ended; `r`: the request that asked for it (calls of one reply share it). The break story places the call in time by them.
            if (log) emit(Object.assign({ type: 'tool_use' }, log, t.isError ? { is_error: true } : {}, { t: new Date().toISOString(), r: requests }));
            const res = { type: 'tool_result', tool_use_id: c.id, content: t.text };
            if (t.isError) res.is_error = true;
            results.push(res);
        }
        const user = { role: 'user', content: results };
        if (r.stopReason === 'max_tokens' && !over && !stopping) user.content.push({ type: 'text', text: CONTINUE });
        append(user);
        if (stopping && !ended) ended = 'cut';
    }
    await tools.killAll();
    emit({ type: 'bbn', event: 'turn-end', ended, requests, messages: messages.length });
    return code;
}

async function main() {
    const model = E.BB_MODEL;
    if (!model || !E.BB_BBN_BASE) throw new Error('bbn: BB_MODEL and BB_BBN_BASE are needed');
    const session = E.BB_BBN_SESSION || '/home/model/.bbn/session.json';
    const prompt = fs.readFileSync(0, 'utf8');
    let messages = [], resumed = false, bad = null;
    if (E.BB_RESUME === '1') {
        try { const m = loadSession(session); if (m) { messages = m; resumed = true; } } catch (e) { bad = e.message; }
    }
    emit({ type: 'bbn', event: 'start', harness: version.NAME, version: version.VERSION, sha256: version.sha256(), model, effort: E.BB_EFFORT || null, resumed, messages: messages.length });
    if (bad) {
        emit({ type: 'bbn', event: 'note', what: `the session can't be read: ${bad}` });
        emit({ type: 'bbn', event: 'turn-end', ended: 'infra', requests: 0, messages: 0 });
        return 75;
    }
    const tools = new Tools({ work: E.BB_BBN_WORK || '/work' });
    const protocol = E.BB_BBN_PROTOCOL || 'anthropic';
    if (!ADAPTERS[protocol]) throw new Error(`bbn: BB_BBN_PROTOCOL ${protocol} is not one of ${Object.keys(ADAPTERS).join(', ')}`);
    const api = new ADAPTERS[protocol]({ base: E.BB_BBN_BASE, model, effort: E.BB_EFFORT, system: SYSTEM, cacheKey: E.BB_BBN_CACHE_KEY });
    let last = null;
    const carried = /^(\d+):(\d+)$/.exec(E.BB_BBN_CONTEXT || '');
    if (carried && resumed) last = { context: +carried[1], chars: +carried[2] };
    const o = { tools, api, prompt, messages, last };
    process.on('SIGINT', () => (o.onInterrupt ? o.onInterrupt() : process.exit(0)));
    process.on('SIGTERM', () => (o.onInterrupt ? o.onInterrupt() : process.exit(0)));
    return turn(o);
}

if (require.main === module) {
    main().then((code) => process.stdout.write('', () => process.exit(code))).catch((e) => {
        emit({ type: 'bbn', event: 'crash', message: String((e && e.stack) || e).slice(0, 2000) });
        process.stdout.write('', () => process.exit(70));
    });
}

module.exports = { turn, repair, loadSession };
