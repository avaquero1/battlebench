'use strict';
// The wire the neutral harness's adapters share (the neutral harness design, 3): one streamed POST to the lane's proxy (the
// box's bridge `http://127.0.0.1:PORT`, or `unix:/path` in tests), the reading of the status, and what a failure is.
// An adapter gives the path, its headers, the body and an `assembler` (`push(chunk)` takes the stream's text, `result()`
// says what came) and `interpret(result)`, which turns a finished stream into the adapter's answer or a retry.
const http = require('http');

/** Where the proxy is: `http://host:port` (the box's bridge) or `unix:/path` (tests). */
function target(base) {
    if (base.startsWith('unix:')) return { socketPath: base.slice(5) };
    const u = new URL(base);
    return { host: u.hostname, port: u.port || 80 };
}

/** Why a status is the provider failing (retry) or the request's own (end the turn); the login's 401 and 403 are ours. */
function classify(status, text) {
    if (status === 401 || status === 403) return 'login';
    if (status === 429 || status === 529 || status === 408 || status >= 500) return 'retry';
    if (/money limit/.test(text)) return 'limit';
    if (/stopped requests for this turn/.test(text)) return 'closed';
    return 'refused';
}

class Wire {
    constructor(base) {
        this.base = target(base);
        this.req = null;
        this.aborted = false;
    }

    /** Stops the request in flight (SIGINT's grace is over): its promise gives { kind: 'aborted' }. */
    abort() { this.aborted = true; if (this.req) this.req.destroy(new Error('aborted')); }

    /** One call. Gives the adapter's `interpret` answer, or { kind: 'retry' | 'refused' | 'limit' | 'closed' | 'login' | 'aborted', status, why }. */
    send({ path, headers, payload, assembler, interpret }) {
        return new Promise((resolve) => {
            let settled = false;
            const settle = (x) => { if (!settled) { settled = true; this.req = null; resolve(x); } };
            const req = http.request(Object.assign({
                method: 'POST', path,
                headers: Object.assign({ 'content-type': 'application/json', 'content-length': payload.length, accept: 'text/event-stream' }, headers),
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
                const a = assembler();
                res.setEncoding('utf8');
                res.on('data', (d) => a.push(d));
                res.on('end', () => settle(interpret(a.result())));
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

module.exports = { Wire, target, classify };
