'use strict';
// The Responses adapter of the neutral harness (design 3, 4): the same job as anthropic.js for OpenAI's Responses API. It
// turns the one tool list into function tools, sends a full request (streamed) through the lane's proxy, and turns the
// streamed reply into the content blocks the session keeps. Everything sent is the harness's own.
//   - store: false, so nothing is kept at the provider and a resume never depends on its memory; include
//     "reasoning.encrypted_content", so the reasoning comes back in the reply and goes into the next request;
//   - reasoning: {effort, summary: "auto"} (the effort is the lane's mapped level; left out when none is given); no sampling
//     settings; max_output_tokens as the Messages adapter's max_tokens (thinking included);
//   - prompt_cache_key: the lane's key for the side (BB_BBN_CACHE_KEY: random, one per side per match, the same in the build and
//     every break), so OpenAI routes the side's requests to the same cache as Codex does with its thread id; the Messages
//     adapter marks its cache with cache_control instead. Left out when the lane gives none;
//   - the system prompt is `instructions`, the five tools are `function` tools with the same names, texts and schemas as the
//     Messages adapter sends (`strict: false`: the schemas have optional arguments);
//   - the provider's items are kept as it sent them and go back unchanged: a `reasoning` item (with its encrypted content)
//     is a `reasoning` block, a message a `text` block and a function call a `tool_use` block (`id` is its call_id), each
//     with the item itself in `item`. A reasoning item the reply ends with (the output cap cut the reply in the reasoning, or
//     before the call it led to) is dropped: the API refuses a reasoning item with nothing after it.
//   - a tool result goes back as `function_call_output` with the same text the Messages adapter sends; the Responses API has
//     no error flag, so `is_error` is not sent (the text says what failed).
const { TOOLS, CAPS } = require('./texts');
const { Wire, target, classify } = require('./wire');

const tools = () => TOOLS.map((t) => ({ type: 'function', name: t.name, description: t.description, parameters: t.parameters, strict: false }));

const userItem = (text) => ({ type: 'message', role: 'user', content: [{ type: 'input_text', text }] });
const asText = (c) => (typeof c === 'string' ? c : JSON.stringify(c));

/** The session's messages as the request's input items (a copy: the session is not changed). */
function inputOf(messages) {
    const input = [];
    for (const m of messages) {
        if (m.role === 'user') {
            if (typeof m.content === 'string') { input.push(userItem(m.content)); continue; }
            for (const b of m.content) {
                if (b.type === 'tool_result') input.push({ type: 'function_call_output', call_id: b.tool_use_id, output: asText(b.content) });
                else if (b.type === 'text') input.push(userItem(b.text));
            }
        } else {
            for (const b of m.content) {
                if (b.type === 'reasoning') input.push(b.item);
                else if (b.type === 'text') input.push(b.item || { type: 'message', role: 'assistant', content: [{ type: 'output_text', text: b.text, annotations: [] }] });
                else if (b.type === 'tool_use') input.push(b.item || { type: 'function_call', call_id: b.id, name: b.name, arguments: JSON.stringify(b.input) });
            }
        }
    }
    return input;
}

/** The request body for one call. */
function body({ model, effort, system, messages, maxTokens = CAPS.maxTokens, cacheKey = null }) {
    return Object.assign({
        model,
        instructions: system,
        input: inputOf(messages),
        tools: tools(),
        tool_choice: 'auto',
        store: false,
        stream: true,
        include: ['reasoning.encrypted_content'],
        reasoning: Object.assign({}, effort ? { effort } : {}, { summary: 'auto' }),
        max_output_tokens: maxTokens,
    }, cacheKey ? { prompt_cache_key: cacheKey } : {});
}

/**
 * Reads one streamed reply into content blocks. `push(chunk)` takes the stream's text; `result()` says what came:
 * { content, stopReason, done (the response completed or ended incomplete), error (a failed response or an error event, or
 * null), dropped }.
 */
function assemble() {
    let buf = '', done = false, error = null, incomplete = null, final = null;
    const items = [];
    const apply = (e) => {
        switch (e.type) {
        case 'response.output_item.added': case 'response.output_item.done':
            if (e.item) items[e.output_index === undefined ? items.length : e.output_index] = e.item;
            break;
        case 'response.completed': done = true; final = e.response || null; break;
        case 'response.incomplete': done = true; final = e.response || null; incomplete = (final && final.incomplete_details && final.incomplete_details.reason) || 'incomplete'; break;
        case 'response.failed': error = Object.assign({ type: 'response.failed' }, e.response && e.response.error); break;
        case 'error': error = { type: e.type, code: e.code || (e.error && e.error.code) || null, message: e.message || (e.error && e.error.message) || '' }; break;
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
            // the response's own list of items when it came with one (it is the whole reply), else the items the stream finished
            const out = final && Array.isArray(final.output) && final.output.length ? final.output : items.filter(Boolean);
            const content = [];
            let dropped = 0, refusal = false;
            for (const it of out) {
                if (it.type === 'reasoning') content.push({ type: 'reasoning', item: it });
                else if (it.type === 'message') {
                    const parts = (it.content || []).filter((p) => p.type === 'output_text' || p.type === 'refusal');
                    if (parts.some((p) => p.type === 'refusal')) refusal = true;
                    const text = parts.map((p) => p.text || p.refusal || '').join('');
                    if (text !== '') content.push({ type: 'text', text, item: it });
                } else if (it.type === 'function_call') {
                    let input = null;
                    try { input = it.arguments === '' || it.arguments === undefined ? {} : JSON.parse(it.arguments); } catch (err) { /* cut */ }
                    if (input && typeof input === 'object' && !Array.isArray(input) && it.status !== 'incomplete') content.push({ type: 'tool_use', id: it.call_id, name: it.name, input, item: it });
                    else dropped++;
                }
            }
            while (content.length && content[content.length - 1].type === 'reasoning') content.pop();
            let stopReason = null;
            if (done) {
                if (refusal || incomplete === 'content_filter') stopReason = 'refusal';
                else if (incomplete === 'max_output_tokens') stopReason = 'max_tokens';
                else if (incomplete) stopReason = 'incomplete';
                else stopReason = content.some((b) => b.type === 'tool_use') ? 'tool_use' : 'end_turn';
            }
            // the request's context: input_tokens counts the cached tokens too; null when the response had no usage
            const u = final && final.usage;
            const context = u && Number.isFinite(u.input_tokens) ? u.input_tokens : null;
            return { content, stopReason, done, error, dropped, context };
        },
    };
}

/** An error code of a failed response that is the request's own (the context is too long, the prompt was refused). */
const OWN = /context_length|invalid_prompt|invalid_request|content_policy|unsupported|model_not_found/;

class Responses {
    constructor({ base, model, effort, maxTokens = CAPS.maxTokens, system, cacheKey }) {
        this.wire = new Wire(base);
        this.model = model;
        this.effort = effort || null;
        this.maxTokens = maxTokens;
        this.system = system;
        this.cacheKey = cacheKey || null;
    }

    /** Stops the request in flight (SIGINT's grace is over): its promise gives { kind: 'aborted' }. */
    abort() { this.wire.abort(); }

    /** One call; the answer is the Messages adapter's: { kind: 'ok', content, stopReason, dropped } or a failure kind. */
    request(messages) {
        const payload = Buffer.from(JSON.stringify(body({ model: this.model, effort: this.effort, system: this.system, messages, maxTokens: this.maxTokens, cacheKey: this.cacheKey })));
        return this.wire.send({
            path: '/responses',
            headers: { authorization: 'Bearer bb1-placeholder-not-a-login', 'user-agent': 'bbn' },
            payload,
            assembler: assemble,
            interpret: (r) => {
                if (r.error) {
                    const own = OWN.test(`${r.error.code || ''} ${r.error.type || ''}`);
                    return { kind: own ? 'refused' : 'retry', status: 200, why: `${r.error.code || r.error.type}: ${r.error.message || ''}`.slice(0, 300) };
                }
                if (!r.done) return { kind: 'retry', status: 200, why: 'the stream ended before the reply was complete' };
                return { kind: 'ok', content: r.content, stopReason: r.stopReason, dropped: r.dropped, context: r.context };
            },
        });
    }
}

module.exports = { Responses, body, inputOf, assemble, classify, target };
