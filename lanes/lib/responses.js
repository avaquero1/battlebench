'use strict';
// The OpenAI Responses API, as the lanes' proxy (proxy.js, --protocol responses) needs to know it: which paths are the
// model's, what a request may carry, and where a response's tokens, model and errors are. Codex CLI speaks it.
//   - The model's endpoint is POST <upstream's path>/responses. Nothing else is forwarded.
//   - Tools are refused unless they are the CLI's own (type function, custom, namespace of those, local_shell) and on
//     the lane's list by name. Codex 0.178 puts its tools in `additional_tools` items of `input`, in namespaces, so the
//     walk goes through both. Provider-side tools (web_search, image_generation, file_search, code_interpreter,
//     computer_use, mcp, …) are refused: they run at the provider, outside the box.
//   - Tokens: `response.completed` (and `response.incomplete`) carry usage: input_tokens counts the cached tokens too,
//     so the ledger's `input` is input_tokens less cached less cache-write tokens, `cacheRead` the cached tokens,
//     `cacheWrite_30m` the cache-write tokens when the provider reports them, and `output` the output tokens, which
//     include the reasoning tokens (also counted apart as `thinking`).
//   - A stream cut before `response.completed` has no usage at all: the proxy writes its guess beside it (prices.js
//     estimate), from the phase's last counted prompt and the deltas it saw stream by (sseUsage's `seen`).
//   - The model the response reports is the `openai-model` response header (Codex reads that one), else the
//     response's `model` field.
const zlib = require('zlib');

const CLIENT_TOOL_TYPES = new Set(['function', 'custom', 'namespace', 'local_shell']);

/** The body of a request as JSON, whatever encoding the CLI used for it (the bytes forwarded stay as they were). A body
 * that decompresses to more than `maxDecoded` bytes throws, before it is all in memory. */
function parseBody(raw, contentEncoding, maxDecoded = 64 * 1024 * 1024) {
    const enc = String(contentEncoding || '').toLowerCase().trim();
    let buf = raw;
    const o = { maxOutputLength: maxDecoded };
    if (enc && enc !== 'identity') {
        if (enc === 'gzip') buf = zlib.gunzipSync(raw, o);
        else if (enc === 'br') buf = zlib.brotliDecompressSync(raw, o);
        else if (enc === 'zstd' && zlib.zstdDecompressSync) buf = zlib.zstdDecompressSync(raw, o);
        else throw new Error(`content-encoding ${enc}`);
    }
    return JSON.parse(buf.toString('utf8'));
}

const isObj = (x) => !!x && typeof x === 'object' && !Array.isArray(x);

/** Why a list of tools (namespaces opened) is not what the checks read, or null. */
function toolsShape(ts, where) {
    if (ts === undefined || ts === null) return null;
    if (!Array.isArray(ts)) return `${where} is not a list`;
    for (let i = 0; i < ts.length; i++) {
        if (!isObj(ts[i])) return `${where}[${i}] is not an object`;
        const b = Array.isArray(ts[i].tools) ? toolsShape(ts[i].tools, `${where}[${i}].tools`) : null;
        if (b) return b;
    }
    return null;
}

/** Why a body's shape can't be checked (the fields the checks read must be what they look for), or null. */
function badShape(j) {
    if (!isObj(j)) return 'the body is not a JSON object';
    if (j.model !== undefined && j.model !== null && typeof j.model !== 'string') return 'model is not a string';
    const t = toolsShape(j.tools, 'tools');
    if (t) return t;
    if (j.input === undefined || j.input === null || typeof j.input === 'string') return null;
    if (!Array.isArray(j.input)) return 'input is not a list or a string';
    for (let i = 0; i < j.input.length; i++) {
        const it = j.input[i];
        if (isObj(it) && it.type === 'additional_tools') { const b = toolsShape(it.tools, `input[${i}].tools`); if (b) return b; }
    }
    return null;
}

/** Every tool of a request, namespaces opened: [{type, name, path}] with path = the names from the outside in. */
function allTools(j) {
    const out = [];
    const walk = (ts, prefix) => {
        for (const t of ts || []) {
            out.push({ type: t.type || null, name: t.name || null, path: `${prefix}${t.name || t.type || ''}` });
            if (Array.isArray(t.tools)) walk(t.tools, `${prefix}${t.name || ''}.`);
        }
    };
    walk(j.tools, '');
    for (const i of j.input || []) if (i && i.type === 'additional_tools') walk(i.tools, '');
    return out;
}

/** Why a request body is refused, or null. Pure: the tests call it with made-up bodies. */
function refuseBody(j, allowedTools) {
    for (const t of allTools(j)) {
        if (!CLIENT_TOOL_TYPES.has(t.type)) return `provider-side or built-in tool ${t.type}${t.name ? ` (${t.name})` : ''}`;
        if (allowedTools && t.name && !allowedTools.includes(t.name)) return `tool ${t.path} is not on the lane's list`;
    }
    if (j.mcp_servers && j.mcp_servers.length) return 'MCP servers (mcp_servers)';
    if (j.container) return 'a provider container (container)';
    if (j.background === true) return 'a background response (background)';
    return null;
}

/** Token counts from a Responses usage block, in the price file's kinds. */
function tokensOf(u, prev = {}) {
    const t = Object.assign({}, prev);
    if (!u) return t;
    const d = u.input_tokens_details || {};
    const cached = d.cached_tokens || 0, written = d.cache_write_tokens || u.cache_write_input_tokens || 0;
    if (u.input_tokens !== undefined && u.input_tokens !== null) {
        t.input = Math.max(0, u.input_tokens - cached - written);
        t.cacheRead = cached;
        if (written) t.cacheWrite_30m = written;
    }
    if (u.output_tokens !== undefined && u.output_tokens !== null) t.output = u.output_tokens;
    return t;
}

/** Thinking (reasoning) tokens, counted apart by the provider; they are part of `output`. */
function thinkingOf(u, prev = null) {
    const n = u && u.output_tokens_details && u.output_tokens_details.reasoning_tokens;
    return typeof n === 'number' ? n : prev;
}

/** The error object of a failed stream, as {error: {type, code, message}} (what the auth module's planLimit reads). */
function errorOf(e) {
    if (e.type === 'response.failed') return { error: Object.assign({}, e.response && e.response.error) };
    return { error: { type: e.type === 'error' ? (e.error && e.error.type) || e.code || 'error' : e.type, code: e.code || (e.error && e.error.code) || null, message: e.message || (e.error && e.error.message) || '' } };
}

/** Reads an SSE stream chunk by chunk and keeps the usage it carries (and a failure, if one comes). `seen` counts the
 * characters of the deltas (text, reasoning summaries, tool arguments): a stream cut before its usage is estimated from
 * them. */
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
                const r = e.response;
                if (typeof e.delta === 'string' && /\.delta$/.test(e.type || '')) seen += e.delta.length;
                if (e.type === 'response.created' && r) model = r.model || model;
                else if ((e.type === 'response.completed' || e.type === 'response.incomplete') && r) {
                    tokens = tokensOf(r.usage, tokens); thinking = thinkingOf(r.usage, thinking); model = r.model || model;
                    if (e.type === 'response.incomplete') stop = (r.incomplete_details && r.incomplete_details.reason) === 'max_output_tokens' ? 'max_tokens' : 'incomplete';
                } else if (e.type === 'response.failed' || e.type === 'error') error = errorOf(e);
            }
        },
        get: () => ({ tokens, stop, model, error, thinking, seen }),
    };
}

/**
 * Codex's compaction prompt (0.178.0, templates/compact/prompt.md): with a custom provider (the lanes' `bb`) Codex
 * compacts on its own client, as a request like the others whose last input is this user message, and `codex exec
 * --json` prints no event for it (seen against the fake, 2026-12-18). So the proxy marks the request.
 */
const COMPACTION_PROMPT = 'You are performing a CONTEXT CHECKPOINT COMPACTION.';

/** Whether a request is Codex's compaction: its last input item is the CLI's own user message with the prompt. */
function isCompaction(j) {
    const input = Array.isArray(j && j.input) ? j.input : [];
    const last = input[input.length - 1];
    if (!isObj(last) || last.type !== 'message' || last.role !== 'user' || !Array.isArray(last.content)) return false;
    return last.content.some((c) => isObj(c) && typeof c.text === 'string' && c.text.startsWith(COMPACTION_PROMPT));
}

/** What a non-stream (JSON) response says: its tokens, thinking tokens and model. */
function jsonUsage(r) {
    return { tokens: tokensOf(r.usage), thinking: thinkingOf(r.usage), model: r.model || null };
}

module.exports = { CLIENT_TOOL_TYPES, COMPACTION_PROMPT, parseBody, badShape, allTools, refuseBody, isCompaction, tokensOf, thinkingOf, errorOf, sseUsage, jsonUsage };
