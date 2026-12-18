'use strict';
// The Messages adapter of the neutral harness (design 3, 4): turns the one tool list into Anthropic's format, sends a full
// request (streamed) through the lane's proxy, and turns the streamed reply into the content blocks the session keeps.
// Everything sent is the harness's own: the model name and the effort come from the lane, the texts from texts.js.
//   - thinking: {type: "adaptive"} and output_config: {effort}, as Claude Code sends them (the effort is left out when no
//     level is given); no sampling settings;
//   - cache breakpoints on the system prompt and on the last message (5-minute lifetime, the API's default): transport,
//     not prompt;
//   - thinking blocks are kept as the provider sent them (with their signatures) and go back unchanged.
const http = require('http');
const { TOOLS, CAPS } = require('./texts');

/** The beta features the requests ask for: thinking between tool calls, the effort level, and the thinking token count. */
const BETAS = ['interleaved-thinking-2025-05-14', 'effort-2025-11-24', 'thinking-token-count-2026-05-13'];

const tools = () => TOOLS.map((t) => ({ name: t.name, description: t.description, input_schema: t.parameters }));

/** The messages with a cache breakpoint on the last block of the last one (a copy: the session is not changed). */
function withCache(messages) {
    if (!messages.length) return messages;
    const out = messages.slice();
    const last = out[out.length - 1];
    const blocks = typeof last.content === 'string' ? [{ type: 'text', text: last.content }] : last.content.slice();
    blocks[blocks.length - 1] = Object.assign({}, blocks[blocks.length - 1], { cache_control: { type: 'ephemeral' } });
    out[out.length - 1] = Object.assign({}, last, { content: blocks });
    return out;
}

/** The request body for one call. */
function body({ model, effort, system, messages, maxTokens = CAPS.maxTokens }) {
    const b = {
        model,
        max_tokens: maxTokens,
        stream: true,
        system: [{ type: 'text', text: system, cache_control: { type: 'ephemeral' } }],
        tools: tools(),
        messages: withCache(messages),
        thinking: { type: 'adaptive' },
    };
    if (effort) b.output_config = { effort };
    return b;
}

/** Where the proxy is: `http://host:port` (the box's bridge) or `unix:/path` (tests). */
function target(base) {
    if (base.startsWith('unix:')) return { socketPath: base.slice(5) };
    const u = new URL(base);
    return { host: u.hostname, port: u.port || 80 };
}

/**
 * Reads one streamed reply into content blocks. `push(chunk)` takes the stream's text; `result()` says what came:
 * { content, stopReason, done (message_stop seen), error (an SSE error event, or null) }.
 */
function assemble() {
    let buf = '', stopReason = null, done = false, error = null;
    const blocks = [];
    const apply = (e) => {
        switch (e.type) {
        case 'content_block_start': {
            const b = Object.assign({}, e.content_block);
            if (b.type === 'tool_use') { b.input = {}; b.partial = ''; }
            if (b.type === 'text' && b.text === undefined) b.text = '';
            if (b.type === 'thinking') { b.thinking = b.thinking || ''; b.signature = b.signature || ''; }
            blocks[e.index] = b;
            break;
        }
        case 'content_block_delta': {
            const b = blocks[e.index], d = e.delta || {};
            if (!b) break;
            if (d.type === 'text_delta') b.text += d.text;
            else if (d.type === 'thinking_delta') b.thinking += d.thinking;
            else if (d.type === 'signature_delta') b.signature += d.signature;
            else if (d.type === 'input_json_delta') b.partial += d.partial_json;
            break;
        }
        case 'content_block_stop': {
            const b = blocks[e.index];
            if (b && b.type === 'tool_use') {
                try { b.input = b.partial === '' ? {} : JSON.parse(b.partial); b.complete = true; } catch (err) { b.complete = false; }
            } else if (b) b.complete = true;
            break;
        }
        case 'message_delta': if (e.delta && e.delta.stop_reason) stopReason = e.delta.stop_reason; break;
        case 'message_stop': done = true; break;
        case 'error': error = e.error || { type: 'api_error', message: 'unknown' }; break;
        default: break;
        }
    };
    return {
        push(chunk) {
            buf += chunk;
            let i;
            while ((i = buf.indexOf('\n')) >= 0) {
                const line = buf.slice(0, i).replace(/\r$/, ''); buf = buf.slice(i + 1);
                if (!line.startsWith('data:')) continue;
                let e; try { e = JSON.parse(line.slice(5).trim()); } catch (err) { continue; }
                apply(e);
            }
        },
        result() {
            // what the session keeps: text, thinking (with its signature), redacted thinking and complete tool calls. An empty
            // text block is refused by the API, and a tool call cut by the output cap has no valid input: both are dropped.
            const content = [];
            let dropped = 0;
            for (const b of blocks) {
                if (!b) continue;
                if (b.type === 'text') { if (b.text !== '') content.push({ type: 'text', text: b.text }); }
                else if (b.type === 'thinking') content.push({ type: 'thinking', thinking: b.thinking, signature: b.signature });
                else if (b.type === 'redacted_thinking') content.push({ type: 'redacted_thinking', data: b.data });
                else if (b.type === 'tool_use') { if (b.complete) content.push({ type: 'tool_use', id: b.id, name: b.name, input: b.input }); else dropped++; }
            }
            return { content, stopReason, done, error, dropped };
        },
    };
}

/** Why a status is the provider failing (retry) or the request's own (end the turn); the login's 401 and 403 are ours. */
function classify(status, text) {
    if (status === 401 || status === 403) return 'login';
    if (status === 429 || status === 529 || status === 408 || status >= 500) return 'retry';
    if (/money limit/.test(text)) return 'limit';
    if (/stopped requests for this turn/.test(text)) return 'closed';
    return 'refused';
}

class Anthropic {
    constructor({ base, model, effort, maxTokens = CAPS.maxTokens, system }) {
        this.base = target(base);
        this.model = model;
        this.effort = effort || null;
        this.maxTokens = maxTokens;
        this.system = system;
        this.req = null;
    }

    /** Stops the request in flight (SIGINT's grace is over): its promise gives { kind: 'aborted' }. */
    abort() { this.aborted = true; if (this.req) this.req.destroy(new Error('aborted')); }

    /**
     * One call. Gives { kind: 'ok', content, stopReason, dropped } or { kind: 'retry' | 'refused' | 'limit' | 'closed' |
     * 'login' | 'aborted', status, why }.
     */
    request(messages) {
        const payload = Buffer.from(JSON.stringify(body({ model: this.model, effort: this.effort, system: this.system, messages, maxTokens: this.maxTokens })));
        return new Promise((resolve) => {
            let settled = false;
            const settle = (x) => { if (!settled) { settled = true; this.req = null; resolve(x); } };
            const req = http.request(Object.assign({
                method: 'POST', path: '/v1/messages',
                headers: {
                    'content-type': 'application/json', 'content-length': payload.length, accept: 'text/event-stream',
                    'x-api-key': 'bb1-placeholder-not-a-key', 'anthropic-version': '2023-06-01', 'anthropic-beta': BETAS.join(','),
                    'user-agent': 'bbn',
                },
            }, this.base), (res) => {
                if (res.statusCode !== 200) {
                    const b = [];
                    res.on('data', (d) => b.push(d));
                    res.on('end', () => {
                        const text = Buffer.concat(b).toString('utf8');
                        settle({ kind: classify(res.statusCode, text), status: res.statusCode, why: text.slice(0, 300) });
                    });
                    res.on('error', () => settle({ kind: 'retry', status: res.statusCode, why: 'the answer was cut' }));
                    return;
                }
                const a = assemble();
                res.setEncoding('utf8');
                res.on('data', (d) => a.push(d));
                const finish = () => {
                    const r = a.result();
                    if (r.error) {
                        const own = r.error.type === 'invalid_request_error';
                        return settle({ kind: own ? 'refused' : 'retry', status: 200, why: `${r.error.type}: ${r.error.message || ''}`.slice(0, 300) });
                    }
                    if (!r.done) return settle({ kind: 'retry', status: 200, why: 'the stream ended before the reply was complete' });
                    settle({ kind: 'ok', content: r.content, stopReason: r.stopReason, dropped: r.dropped });
                };
                res.on('end', finish);
                res.on('error', () => settle({ kind: this.aborted ? 'aborted' : 'retry', status: 200, why: 'the stream was cut' }));
                res.on('aborted', () => settle({ kind: this.aborted ? 'aborted' : 'retry', status: 200, why: 'the stream was cut' }));
            });
            this.req = req;
            req.setTimeout(15 * 60 * 1000, () => req.destroy(new Error('no data for 15 minutes')));
            req.on('error', (e) => settle(this.aborted ? { kind: 'aborted', status: 0, why: e.message } : { kind: 'retry', status: 0, why: e.code || e.message }));
            req.end(payload);
        });
    }
}

module.exports = { Anthropic, BETAS, body, withCache, assemble, classify, target };
