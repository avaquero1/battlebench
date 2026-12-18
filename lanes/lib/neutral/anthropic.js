'use strict';
// The Messages adapter of the neutral harness (design 3, 4): turns the one tool list into Anthropic's format, sends a full
// request (streamed) through the lane's proxy, and turns the streamed reply into the content blocks the session keeps.
// Everything sent is the harness's own: the model name and the effort come from the lane, the texts from texts.js.
//   - thinking: {type: "adaptive"} and output_config: {effort}, as Claude Code sends them (the effort is left out when no
//     level is given); no sampling settings;
//   - cache breakpoints on the system prompt and on the last message (5-minute lifetime, the API's default): transport,
//     not prompt;
//   - thinking blocks are kept as the provider sent them (with their signatures) and go back unchanged.
const { TOOLS, CAPS } = require('./texts');
const { Wire, target, classify } = require('./wire');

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

/**
 * Reads one streamed reply into content blocks. `push(chunk)` takes the stream's text; `result()` says what came:
 * { content, stopReason, done (message_stop seen), error (an SSE error event, or null) }.
 */
function assemble() {
    let buf = '', stopReason = null, done = false, error = null;
    const blocks = [];
    const usage = {}; // the prompt's token counts: message_start has them, message_delta may repeat them with their final values
    const take = (u) => {
        for (const k of ['input_tokens', 'cache_read_input_tokens', 'cache_creation_input_tokens']) if (u && Number.isFinite(u[k]) && !(u[k] === 0 && usage[k] > 0)) usage[k] = u[k]; // a 0 later in the stream doesn't erase a count
    };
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
        case 'message_start': take(e.message && e.message.usage); break;
        case 'message_delta': if (e.delta && e.delta.stop_reason) stopReason = e.delta.stop_reason; take(e.usage); break;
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
            // the request's context (design 5.1): input + cache read + cache write, null when the stream had no counts
            const has = Object.keys(usage).length > 0;
            const context = has ? (usage.input_tokens || 0) + (usage.cache_read_input_tokens || 0) + (usage.cache_creation_input_tokens || 0) : null;
            return { content, stopReason, done, error, dropped, context };
        },
    };
}

class Anthropic {
    constructor({ base, model, effort, maxTokens = CAPS.maxTokens, system }) {
        this.wire = new Wire(base);
        this.model = model;
        this.effort = effort || null;
        this.maxTokens = maxTokens;
        this.system = system;
    }

    /** Stops the request in flight (SIGINT's grace is over): its promise gives { kind: 'aborted' }. */
    abort() { this.wire.abort(); }

    /**
     * One call. Gives { kind: 'ok', content, stopReason, dropped, context (tokens, or null) } or { kind: 'retry' | 'refused' | 'limit' | 'closed' |
     * 'login' | 'aborted', status, why }.
     */
    request(messages) {
        const payload = Buffer.from(JSON.stringify(body({ model: this.model, effort: this.effort, system: this.system, messages, maxTokens: this.maxTokens })));
        return this.wire.send({
            path: '/v1/messages',
            headers: { 'x-api-key': 'bb1-placeholder-not-a-key', 'anthropic-version': '2023-06-01', 'anthropic-beta': BETAS.join(','), 'user-agent': 'bbn' },
            payload,
            assembler: assemble,
            interpret: (r) => {
                if (r.error) {
                    const own = r.error.type === 'invalid_request_error';
                    return { kind: own ? 'refused' : 'retry', status: 200, why: `${r.error.type}: ${r.error.message || ''}`.slice(0, 300) };
                }
                if (!r.done) return { kind: 'retry', status: 200, why: 'the stream ended before the reply was complete' };
                return { kind: 'ok', content: r.content, stopReason: r.stopReason, dropped: r.dropped, context: r.context };
            },
        });
    }
}

module.exports = { Anthropic, BETAS, body, withCache, assemble, classify, target };
