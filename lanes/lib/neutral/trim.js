'use strict';
// The trim (the neutral harness design, 5.1): the one rule every model gets when its conversation grows. No summaries: a
// summary is written by a model, so its quality would be one more variable. When a request's context (input + cache read +
// cache write, as the provider counts it) passed CAPS.trimAbove tokens, the bodies of the oldest tool results are replaced
// with a stub, `[output removed to save room: N characters]`, until the next request should be under CAPS.trimTo tokens.
// Never touched: the system prompt (it is not a message), every user text, every reply of the model (its thinking, reasoning
// items, text and calls), and the CAPS.keepResults newest tool results. A trim changes the body of a tool result and nothing
// else: no message and no block is removed, so a reasoning item stays with the item after it and every call keeps its
// result. The same on both protocols: it works on the session's blocks, which both adapters send as they are.
const { STUB, CAPS } = require('./texts');

/**
 * The size of one block in characters: its text, thinking (with the signature), call (name and arguments) or reasoning item.
 * The same count for both protocols: the provider's own copy of a text or a call (`item`) and the ids are not counted.
 */
function blockSize(b) {
    switch (b.type) {
    case 'tool_result': return typeof b.content === 'string' ? b.content.length : JSON.stringify(b.content).length;
    case 'text': return b.text.length;
    case 'thinking': return b.thinking.length + (b.signature || '').length;
    case 'redacted_thinking': return (b.data || '').length;
    case 'tool_use': return b.name.length + JSON.stringify(b.input).length;
    case 'reasoning': return JSON.stringify(b.item).length;
    default: return JSON.stringify(b).length;
    }
}

/** The size of a conversation in characters: what the estimate of tokens is calibrated on. */
function sizeOf(messages) {
    let n = 0;
    for (const m of messages) n += typeof m.content === 'string' ? m.content.length : m.content.reduce((a, b) => a + blockSize(b), 0);
    return n;
}

/** The text of a tool result block (a string; a block list is read as its JSON, which is what the Responses adapter sends). */
const textOf = (b) => (typeof b.content === 'string' ? b.content : JSON.stringify(b.content));

/** True for a result the trim has already cut. */
const isStub = (text) => /^\[output removed to save room: \d+ characters\]$/.test(text);

/**
 * Trims `messages` in place. `last` is the last request's { context (tokens), chars (the conversation's size when it was
 * sent) }: the estimate of what a cut saves is each character's share of that request's tokens. Gives null when nothing is
 * to be done (no request yet, the context is not over the line, or no result can be cut), else
 * { before, after (the estimate), reached (after < trimTo), results (cut now), chars (cut now), changed (message indexes) }.
 */
function trim(messages, last, caps = CAPS) {
    if (!last || !(last.context > caps.trimAbove) || !(last.chars > 0)) return null;
    const perChar = last.context / last.chars;
    // the estimate of the next request: the last one, and what was added since (the reply, the results, the prompt)
    let est = last.context + (sizeOf(messages) - last.chars) * perChar;
    const before = Math.round(est);
    // every tool result, oldest first: the newest `keepResults` are out of reach
    const results = [];
    messages.forEach((m, i) => {
        if (m.role !== 'user' || !Array.isArray(m.content)) return;
        m.content.forEach((b, j) => { if (b.type === 'tool_result') results.push({ i, j }); });
    });
    const reach = results.slice(0, Math.max(0, results.length - caps.keepResults));
    const changed = new Set();
    let cutResults = 0, cutChars = 0;
    for (const { i, j } of reach) {
        if (est < caps.trimTo) break;
        const b = messages[i].content[j];
        const text = textOf(b);
        if (isStub(text)) continue;
        const stub = STUB(text.length);
        if (stub.length >= text.length) continue; // nothing to gain
        messages[i].content[j] = Object.assign({}, b, { content: stub });
        est -= (text.length - stub.length) * perChar;
        changed.add(i); cutResults++; cutChars += text.length - stub.length;
    }
    if (!cutResults) return null;
    return { before, after: Math.round(est), reached: est < caps.trimTo, results: cutResults, chars: cutChars, changed: [...changed].sort((a, b) => a - b) };
}

module.exports = { trim, sizeOf, isStub };
