'use strict';
// The lanes' shared proxy (lanes/lib/proxy.js), with the api-key lane's login: provider-side tools, the money limit,
// token counts, and the secret from a file or an environment variable. Against a FAKE Anthropic upstream: no model is
// called, no network is used, and the secret is a random test token. Copied from Screeps Bench's lane tests.
// Run: node --test lanes/       (tests/lane.rs runs it under cargo test)
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const os = require('os');
const proxy = require('../proxy');
const sockets = require('../sock');
const prices = require('../prices');
const { TMP, P, HAIKU, TOKEN, TOKEN_FILE, TOKEN_SHA, startFake, startProxy, readJsonl, call, tool, msg, tokenHits } = require('./helpers');

test('proxy: a cut Claude stream is estimated from the prompt it counted and the deltas that streamed by', () => {
    const u = proxy.sseUsage();
    u.push('data: {"type":"message_start","message":{"usage":{"input_tokens":5000,"cache_read_input_tokens":20000,"output_tokens":1}}}\n');
    u.push(`data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"${'a'.repeat(4000)}"}}\n`);
    u.push(`data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"${'b'.repeat(400)}"}}\n`);
    const g = u.get();
    assert.strictEqual(g.seen, 4400);
    // the counted prompt wins over the phase's last one; the output is the deltas / 4, not the 1 counted at the start
    assert.deepStrictEqual(prices.estimate({ counted: g.tokens, lastPrompt: { input: 7 }, bodyBytes: 999, seenChars: g.seen }), { input: 5000, cacheRead: 20000, output: 1100 });
    // the first request of a phase, cut before any count: its body's bytes / 4, all uncached
    assert.deepStrictEqual(prices.estimate({ bodyBytes: 4001 }), { input: 1001, output: 0 });
    // a reservation: the last counted prompt and the output asked for
    assert.deepStrictEqual(prices.estimate({ lastPrompt: { input: 10, cacheRead: 90 }, bodyBytes: 4001, output: 8000 }), { input: 10, cacheRead: 90, output: 8000 });
    // the sum: an estimate below the counts adds nothing; the last counted prompt is kept for the next estimate
    const led = [
        { type: 'request', model: 'claude-haiku-5-5', tokens: { input: 100, cacheRead: 1000, output: 10 } },
        { type: 'request', model: 'claude-haiku-5-5', tokens: { input: 5, output: 1 }, partial: true, estimate: { input: 5, output: 1001 } },
        { type: 'request', model: 'claude-haiku-5-5', tokens: {}, usage: 'missing' },
    ].map((x) => JSON.stringify(x)).join('\n');
    const sum = prices.sumLedger(led, (m) => prices.row(P, m));
    assert.strictEqual(sum.estimated, 1);
    assert.ok(Math.abs(sum.estimateUsd - 1000 * HAIKU.output / 1e6) < 1e-9, `${sum.estimateUsd}`);
    assert.deepStrictEqual(sum.lastPrompt, { input: 5 });
});

test('proxy: provider-side tools, MCP servers and tools off the list are refused, and nothing reaches the upstream', async () => {
    assert.match(proxy.refuseBody({ tools: [{ type: 'web_search_20250305', name: 'web_search' }] }, null), /provider-side.*web_search_20250305/);
    assert.match(proxy.refuseBody({ tools: [{ type: 'web_fetch_20250910', name: 'web_fetch' }] }, null), /web_fetch/);
    assert.match(proxy.refuseBody({ tools: [{ type: 'code_execution_20250825', name: 'code_execution' }] }, null), /code_execution/);
    assert.match(proxy.refuseBody({ tools: [tool('Bash'), tool('WebFetch')] }, ['Bash']), /WebFetch is not on the lane's list/);
    assert.match(proxy.refuseBody({ mcp_servers: [{ type: 'url', url: 'https://x' }] }, null), /MCP/);
    // what Claude Code 2.1.300 sends when the model set its settings (review #7, tools/settings-probe.js): advisorModel, ENABLE_TOOL_SEARCH
    assert.match(proxy.refuseBody({ tools: [tool('Bash'), { type: 'advisor_20260301', name: 'advisor', model: 'claude-opus-5-5' }] }, ['Bash']), /provider-side.*advisor_20260301/);
    assert.match(proxy.refuseBody({ tools: [tool('Bash'), tool('DeferredToolPlaceholder')] }, ['Bash']), /DeferredToolPlaceholder is not on the lane's list/);
    assert.strictEqual(proxy.refuseBody({ tools: [tool('Bash'), { type: 'custom', name: 'Read' }] }, ['Bash', 'Read']), null);

    const fake = await startFake('p-tools', { steps: [{ text: 'hello' }] });
    const px = await startProxy('p-tools', fake);
    let r = await call(px.sock, msg({ tools: [tool('Bash'), { type: 'web_search_20250305', name: 'web_search', max_uses: 5 }] }));
    assert.strictEqual(r.status, 400);
    assert.match(r.body, /provider-side/);
    r = await call(px.sock, msg({ tools: [tool('Bash'), tool('WebSearch')] }));
    assert.strictEqual(r.status, 400);
    r = await call(px.sock, msg(), { pathName: '/api/oauth/profile' }); // not a model endpoint
    assert.strictEqual(r.status, 404);
    assert.strictEqual(fake.log().length, 0, 'nothing was forwarded');
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['blocked', 'blocked']); // the model's side (review #7): no infra, no void
    r = await call(px.sock, msg()); // an allowed request goes through
    assert.strictEqual(r.status, 200);
    assert.strictEqual(fake.log().length, 1);
    px.stop(); fake.stop();
});

test('proxy: the money limit refuses every request once the ledger reaches the phase\'s limit, and a closed turn refuses too', async () => {
    const fake = await startFake('p-limit', { steps: [{ text: 'a' }, { text: 'b' }] });
    // A ledger that already holds $0.0005125 of Haiku requests; limit $0.001.
    const one = JSON.stringify({ type: 'request', model: 'claude-haiku-5-5', tokens: { input: 1000, cacheRead: 20000, cacheWrite_5m: 500, output: 300 } });
    const px = await startProxy('p-limit', fake, { usd: 0.001, ledger: `${one}\n` });
    assert.strictEqual((await call(px.sock, msg())).status, 200); // $0.0005 < $0.001: forwarded, and now $0.001025
    const r = await call(px.sock, msg());
    assert.strictEqual(r.status, 400);
    assert.match(r.body, /money limit is used up/);
    assert.strictEqual((await call(px.sock, msg())).status, 400);
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['request', 'request', 'limit']); // one limit line, however many refusals
    assert.strictEqual(fake.log().length, 1);
    // A closed turn (the runner's cut): refused with the reason.
    fs.writeFileSync(path.join(px.dir, 'control', 'closed'), 'paused: test\n');
    assert.match((await call(px.sock, msg({ messages: [{ role: 'user', content: 'x' }] }))).body, /paused: test/);
    px.stop(); fake.stop();
});

test('proxy: tokens are counted from the stream and from a JSON body, in the price file\'s kinds', async () => {
    const u = { input: 1234, cacheRead: 56789, cacheWrite_5m: 300, cacheWrite_1h: 700, output: 4321 };
    const fake = await startFake('p-count', { steps: [{ tool: 'Bash', input: { command: 'ls' }, usage: u }, { tool: 'Bash', input: { command: 'ls' }, usage: u }], model: null });
    const px = await startProxy('p-count', fake);
    assert.strictEqual((await call(px.sock, msg())).status, 200);
    assert.strictEqual((await call(px.sock, msg({ stream: false, messages: [{ role: 'user', content: 'a' }, { role: 'assistant', content: 'b' }, { role: 'user', content: 'c' }] }))).status, 200);
    assert.strictEqual((await call(px.sock, msg({ model: 'claude-haiku-5-5-20261001' }))).status, 200); // a dated id: priced as its row
    const l = px.ledger().filter((x) => x.type === 'request');
    assert.strictEqual(l.length, 3);
    for (const x of l) assert.deepStrictEqual(x.tokens, u);
    assert.strictEqual(l[2].model, 'claude-haiku-5-5');
    assert.strictEqual(l[2].modelSent, 'claude-haiku-5-5-20261001');
    const sum = prices.sumLedger(fs.readFileSync(path.join(px.dir, 'ledger.jsonl'), 'utf8'), (m) => prices.row(P, m));
    const one = prices.priceRequest(HAIKU, u).usd;
    assert.ok(Math.abs(sum.usd - 3 * one) < 1e-6, `${sum.usd} vs ${3 * one}`); // the ledger sum is rounded to 1e-6
    // The pure parts: a message_delta's output count replaces the start's; a missing 5m/1h split counts as 5m.
    const s = proxy.sseUsage();
    s.push('event: message_start\ndata: {"type":"message_start","message":{"usage":{"input_tokens":5,"cache_creation_input_tokens":9,"cache_read_input_tokens":7,"output_tokens":1}}}\n\n');
    s.push('event: message_delta\ndata: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":42}}\n\n');
    assert.deepStrictEqual(s.get().tokens, { input: 5, cacheRead: 7, cacheWrite_5m: 9, cacheWrite_1h: 0, output: 42 });
    // Upstream errors: a 529 then a success = a retry line; a plan 429 = a plan-limit line (the runner pauses the turn).
    px.stop(); fake.stop();
    const fake2 = await startFake('p-errors', { steps: [{ status: 529 }, { text: 'ok' }], byCall: true });
    const px2 = await startProxy('p-errors', fake2);
    assert.strictEqual((await call(px2.sock, msg())).status, 529);
    assert.strictEqual((await call(px2.sock, msg({ messages: [{ role: 'user', content: 'a' }, { role: 'assistant', content: 'b' }, { role: 'user', content: 'c' }] }))).status, 200);
    assert.deepStrictEqual(px2.ledger().map((x) => x.type), ['upstream-error', 'retry', 'request']);
    px2.stop(); fake2.stop();
    // With the api-key login a 429 is a provider error like any other (only a plan lane's auth knows a plan window).
    const fake3 = await startFake('p-429', { steps: [{ status: 429, headers: { 'anthropic-ratelimit-unified-status': 'rejected' } }] });
    const px3 = await startProxy('p-429', fake3);
    assert.strictEqual((await call(px3.sock, msg())).status, 429);
    assert.deepStrictEqual(px3.ledger().map((x) => x.type), ['upstream-error']);
    px3.stop(); fake3.stop();
});

test('proxy: the key goes upstream in place of the box\'s placeholder, is never logged, and an unsafe token file is refused', async () => {
    const fake = await startFake('p-login', { steps: [{ text: 'ok' }] });
    const px = await startProxy('p-login', fake);
    assert.strictEqual((await call(px.sock, msg(), { headers: { 'x-api-key': 'sk-ant-box-should-not-pass' } })).status, 200);
    const f = fake.log()[0];
    assert.strictEqual(f.authOk, true, 'the upstream got the test token (checked by its sha256)');
    assert.ok(f.xApiKey, 'the key went as x-api-key');
    assert.ok(!f.headerNames.includes('authorization'));
    const up = readJsonl(path.join(px.dir, 'proxy.log')).find((x) => x.event === 'up');
    assert.strictEqual(up.tokenSha256, TOKEN_SHA.slice(0, 12));
    assert.deepStrictEqual(tokenHits(path.join(TMP, 'p-login')), []);
    px.stop(); fake.stop();
    // Mode 644, a link, an empty file: the proxy won't start, and says why without the token.
    const bad = path.join(TMP, 'secrets', 'bad-token');
    fs.writeFileSync(bad, `${TOKEN}\n`, { mode: 0o644 }); fs.chmodSync(bad, 0o644);
    let r = await startProxy('p-login-644', fake, { tokenFile: bad });
    assert.strictEqual(r.exitCode, 3); assert.match(r.err, /mode 644/); assert.ok(!r.err.includes(TOKEN));
    const link = path.join(TMP, 'secrets', 'link-token');
    fs.symlinkSync(TOKEN_FILE, link);
    r = await startProxy('p-login-link', fake, { tokenFile: link });
    assert.strictEqual(r.exitCode, 3); assert.match(r.err, /not a regular file/);
    fs.rmSync(bad); fs.rmSync(link);
});

// ---- the night and the cap -------------------------------------------------------------------------------------------

test('proxy: the login from an environment variable goes upstream, is removed from the proxy\'s environment, and is never logged', async () => {
    const fake = await startFake('p-env', { steps: [{ text: 'ok' }] });
    const px = await startProxy('p-env', fake, { tokenEnv: TOKEN });
    assert.strictEqual((await call(px.sock, msg())).status, 200);
    assert.strictEqual(fake.log()[0].authOk, true);
    assert.deepStrictEqual(tokenHits(path.join(TMP, 'p-env')), []);
    assert.strictEqual(proxy.envToken.length, 1);
    process.env.BB_TEST_ENV_TOKEN = 'abc';
    assert.strictEqual(proxy.envToken('BB_TEST_ENV_TOKEN'), 'abc');
    assert.strictEqual(process.env.BB_TEST_ENV_TOKEN, undefined, 'read once, then gone from the environment');
    assert.throws(() => proxy.envToken('BB_TEST_ENV_TOKEN'), /must hold the token/);
    px.stop(); fake.stop();
});

test('sockets: a path that fits stays in its folder; a deeper one goes in a short temp folder; none fits: a clear error', () => {
    const short = path.join(TMP, 's');
    const a = sockets.make(short, 'proxy.sock');
    assert.deepStrictEqual([a.dir, a.moved], [short, false]);
    const deep = path.join(TMP, 'd'.repeat(120), 'sock');
    assert.ok(Buffer.byteLength(path.join(deep, 'proxy.sock')) > 108);
    const b = sockets.make(deep, 'proxy.sock');
    assert.ok(b.moved && b.dir.startsWith(path.join(os.tmpdir(), 'bb-sock-')) && Buffer.byteLength(b.path) <= sockets.MAX, b.path);
    assert.strictEqual(fs.statSync(b.dir).mode & 0o777, 0o700);
    const p = sockets.plan(deep, 'proxy.sock');
    assert.strictEqual(p.bytes, Buffer.byteLength(b.path), 'the plan has the length the lane uses');
    b.remove();
    assert.ok(!fs.existsSync(b.dir), 'removed after the turn');
    const was = process.env.TMPDIR;
    process.env.TMPDIR = path.join(TMP, 't'.repeat(110));
    try {
        assert.strictEqual(sockets.plan(deep, 'proxy.sock').fits, false);
        assert.throws(() => sockets.make(deep, 'proxy.sock'), /bytes, and a unix socket path must fit in 107.*set TMPDIR to a shorter one/);
    } finally { if (was === undefined) delete process.env.TMPDIR; else process.env.TMPDIR = was; }
});

test('proxy: a socket it can\'t listen on ends it at once (exit 4) with the reason, not a wait', async () => {
    const fake = await startFake('p-listen', { steps: [{ text: 'a' }] });
    const dir = path.join(TMP, 'p-listen', 'l'.repeat(100));
    fs.mkdirSync(dir, { recursive: true });
    const listen = path.join(dir, 'proxy.sock');
    const t0 = Date.now();
    const r = await startProxy('p-listen', fake, { listen });
    assert.strictEqual(r.exitCode, 4, r.err);
    assert.ok(Date.now() - t0 < 5000, `took ${Date.now() - t0} ms`);
    assert.match(r.err, /proxy: can't listen on .*proxy\.sock: \w+; the socket path .* is \d+ bytes, and a unix socket path must fit in 107/);
    const log = readJsonl(path.join(TMP, 'p-listen', 'proxy', 'proxy.log'));
    assert.match(log.find((x) => x.event === 'no-listen').why, /must fit in 107/);
    fake.stop();
});

// ---- one model per side -----------------------------------------------------------------------------------------------

const { spawnSync } = require('child_process');
const LANES = path.resolve(__dirname, '..', '..');
const SIDE_MODEL = 'claude-opus-5-5';
const MODEL_VARS = ['ANTHROPIC_SMALL_FAST_MODEL', 'ANTHROPIC_DEFAULT_HAIKU_MODEL', 'ANTHROPIC_DEFAULT_SONNET_MODEL', 'ANTHROPIC_DEFAULT_OPUS_MODEL', 'CLAUDE_CODE_SUBAGENT_MODEL'];

/** What a lane's lane.js hands to claude-turn's run(), read in a child (the lane runs when it is required). */
function laneLogin(dir) {
    const code = `const ct = require(${JSON.stringify(path.join(LANES, 'lib', 'claude-turn.js'))});
        let login; ct.run = (l) => { login = l; };
        require(${JSON.stringify(path.join(LANES, dir, 'lane.js'))});
        console.log(JSON.stringify({ login, boxEnv: ct.loginBoxEnv(login, process.env.BB_MODEL), proxyArgs: ct.proxyModelArgs(login, process.env.BB_MODEL) }));`;
    const env = { PATH: process.env.PATH, BB_LANE_DIR: path.join(LANES, dir), BB_LANE: dir, BB_MODEL: SIDE_MODEL, BB_LEDGER: '/dev/null', BB_LOG: '/dev/null', BB_STATE: '/dev/null' };
    const r = spawnSync(process.execPath, ['-e', code], { encoding: 'utf8', env });
    assert.strictEqual(r.status, 0, r.stderr);
    return JSON.parse(r.stdout);
}

for (const dir of ['api-key/claude', 'plan/claude', 'plan/minimax']) {
    test(`${dir}: the CLI's every model setting is the side's model, and the proxy refuses any other model (off-model in the ledger)`, async (t) => {
        if (!fs.existsSync(path.join(LANES, dir, 'lane.js'))) return t.skip(`lanes/${dir} is private and not in this copy`);
        const { boxEnv, proxyArgs } = laneLogin(dir);
        for (const v of MODEL_VARS) assert.ok(boxEnv.includes(`${v}=${SIDE_MODEL}`), `${v} is the side's model`);
        assert.deepStrictEqual(proxyArgs, ['--model', SIDE_MODEL], 'the proxy is started with the side\'s model');
        const name = `p-onemodel-${dir.replace('/', '-')}`;
        const fake = await startFake(name, { steps: [{ text: 'a' }, { text: 'b' }] });
        const px = await startProxy(name, fake, { auth: path.join(LANES, dir, 'auth.js'), model: proxyArgs[1] });
        // the CLI's background request for a small model, or a subagent's: refused, and nothing reaches the upstream
        for (const m of ['claude-haiku-5-5', 'claude-sonnet-5-5', 'claude-fable-5-2']) {
            const r = await call(px.sock, msg({ model: m }));
            assert.strictEqual(r.status, 400, `${m} is refused`);
            assert.match(r.body, new RegExp(`runs ${SIDE_MODEL} only \\(asked: ${m}\\)`));
        }
        assert.strictEqual(fake.log().length, 0, 'nothing was forwarded');
        const off = px.ledger().filter((x) => x.type === 'off-model');
        assert.deepStrictEqual(off.map((x) => [x.model, x.count]), [['claude-haiku-5-5', false], ['claude-sonnet-5-5', false], ['claude-fable-5-2', false]]);
        assert.ok(!px.ledger().some((x) => x.type === 'request'), 'a refused request is not a request line');
        // the side's own model goes through, and is a request line
        assert.strictEqual((await call(px.sock, msg({ model: SIDE_MODEL }))).status, 200);
        assert.deepStrictEqual(px.ledger().filter((x) => x.type === 'request').map((x) => x.model), [SIDE_MODEL]);
        assert.strictEqual(fake.log().length, 1);
        px.stop(); fake.stop();
    });
}

test('proxy: an error inside a 200 stream is the provider failing unless it is the request\'s own, and a 401 or 403 is our login', async () => {
    const fake = await startFake('p-sse-error', { steps: [
        { sseError: { type: 'overloaded_error', message: 'Overloaded' } }, { sseError: { type: 'invalid_request_error', message: 'prompt is too long' } },
        { status: 401, body: { type: 'error', error: { type: 'authentication_error', message: 'invalid x-api-key' } } }, { status: 403 }, { text: 'ok' },
    ], byCall: true });
    const px = await startProxy('p-sse-error', fake);
    for (const want of [200, 200, 401, 403, 200]) assert.strictEqual((await call(px.sock, msg())).status, want);
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['request', 'upstream-error', 'retry', 'request', 'infra', 'infra', 'request']);
    assert.deepStrictEqual([l[1].status, l[1].code, l[1].what], [200, 'overloaded_error', 'Overloaded']);
    assert.strictEqual(l[0].usage, undefined, 'message_start carried the usage');
    assert.strictEqual(l[3].streamError, 'prompt is too long');
    assert.match(l[4].what, /refused the benchmark's login \(401: invalid x-api-key\)/);
    px.stop(); fake.stop();
});

test('proxy: a body of the wrong shape gets a 400 with nothing in the ledger, and the proxy keeps serving', async () => {
    const fake = await startFake('p-shapes', { steps: [{ text: 'ok' }] });
    const px = await startProxy('p-shapes', fake);
    const http = require('http');
    const raw = (buf) => new Promise((resolve) => {
        const req = http.request({ socketPath: px.sock, method: 'POST', path: '/v1/messages', headers: { 'content-type': 'application/json', 'content-length': buf.length } }, (res) => { res.resume(); res.on('end', () => resolve(res.statusCode)); });
        req.on('error', (e) => resolve(e.code)); req.end(buf);
    });
    for (const b of ['null', '"x"', '[]', '{"tools":[null]}', '{"tools":{"a":1}}', '{"model":5}', '{"model":["claude-haiku-5-5"]}']) assert.strictEqual(await raw(Buffer.from(b)), 400, b);
    assert.strictEqual(px.child.exitCode, null, 'the proxy is still up');
    assert.strictEqual((await call(px.sock, msg())).status, 200);
    assert.deepStrictEqual(px.ledger().map((x) => x.type), ['request']);
    assert.strictEqual(proxy.badShape({ model: 'm', tools: [tool('Bash')] }), null);
    px.stop(); fake.stop();
});

// ---- limits on what a request can make the proxy write or hold --------------------------------------------------------

const lineLengths = (file) => fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => l.length);

test('proxy: a long string in a request is cut to 200 characters in the ledger and the log, and both files stay small', async () => {
    const fake = await startFake('p-long', { steps: [{ text: 'a' }], byCall: true });
    const px = await startProxy('p-long', fake, { model: 'claude-haiku-5-5' });
    const big = 'M'.repeat(2e6);
    // a model name, a tool name, an effort and a thinking type, 2 MB each; the proxy forwards none of the first two
    let r = await call(px.sock, msg({ model: big }));
    assert.strictEqual(r.status, 400);
    assert.ok(r.body.length < 1000, `the refusal echoes ${r.body.length} bytes`);
    r = await call(px.sock, msg({ tools: [tool(big)] }));
    assert.strictEqual(r.status, 400);
    assert.ok(r.body.length < 1000, `the refusal echoes ${r.body.length} bytes`);
    r = await call(px.sock, msg({ output_config: { effort: big }, thinking: { type: big } }));
    assert.strictEqual(r.status, 200);
    assert.strictEqual(fake.log().length, 1, 'only the last request was forwarded');
    const led = path.join(px.dir, 'ledger.jsonl'), plog = path.join(px.dir, 'proxy.log');
    assert.ok(fs.statSync(led).size < 5000, `the ledger is ${fs.statSync(led).size} bytes`);
    assert.ok(fs.statSync(plog).size < 8000, `the log is ${fs.statSync(plog).size} bytes`);
    assert.ok(Math.max(...lineLengths(led), ...lineLengths(plog)) < 1500, 'no line is long');
    const off = px.ledger().find((x) => x.type === 'off-model');
    assert.match(off.model, /^M{200}…\[\+1999800 chars\]$/);
    const blocked = px.ledger().find((x) => x.type === 'blocked').why;
    assert.ok(blocked.length < 260 && /…\[\+\d+ chars\]$/.test(blocked), blocked.slice(0, 300));
    px.stop(); fake.stop();
});

test('proxy: more connections or pending requests than the caps are refused, not served, and the proxy keeps serving', async () => {
    const net = require('net');
    const fake = await startFake('p-caps', { steps: Array.from({ length: 4 }, () => ({ text: 'a', delayMs: 1500 })), byCall: true });
    const px = await startProxy('p-caps', fake, { args: ['--max-connections', '4', '--max-pending', '2'] });
    // pending: two requests wait for the upstream; a third is a 400 at once, and only two reach the upstream
    const t0 = Date.now();
    const rs = await Promise.all([0, 1, 2].map((i) => new Promise((resolve) => setTimeout(() => call(px.sock, msg()).then((r) => resolve(Object.assign(r, { ms: Date.now() - t0 }))), i * 100))));
    const refused = rs.filter((r) => r.status === 400);
    assert.deepStrictEqual(rs.map((r) => r.status).sort(), [200, 200, 400]);
    assert.ok(refused[0].ms < 1000, `refused after ${refused[0].ms} ms`);
    assert.match(refused[0].body, /too many requests at once/);
    assert.strictEqual(fake.log().filter((x) => x.main).length, 2);
    assert.ok(!px.ledger().some((x) => x.type === 'infra' || x.type === 'upstream-error'), 'a refusal is the model\'s own, not a void');
    px.stop();
    // connections: six idle sockets on a fresh proxy; it takes four and drops the rest
    const px2 = await startProxy('p-caps2', fake, { args: ['--max-connections', '4', '--max-pending', '2'] });
    const socks = [];
    let closed = 0;
    for (let i = 0; i < 6; i++) {
        const c = net.connect(px2.sock);
        c.on('error', () => {}); c.on('close', () => { closed++; });
        socks.push(c);
        await new Promise((r) => setTimeout(r, 50));
    }
    await new Promise((r) => setTimeout(r, 300));
    assert.strictEqual(closed, 2, `${closed} of 6 sockets were dropped`);
    for (const c of socks) c.destroy();
    await new Promise((r) => setTimeout(r, 300));
    assert.strictEqual(px2.child.exitCode, null, 'the proxy is still up');
    assert.strictEqual((await call(px2.sock, msg())).status, 200);
    px2.stop(); fake.stop();
});

test('proxy: an output cap that is not a positive whole number is a 400, and reserves nothing', async () => {
    const fake = await startFake('p-cap8', { steps: [{ text: 'ok' }], byCall: true });
    const px = await startProxy('p-cap8', fake, { usd: 0.003 });
    for (const cap of [-1e12, -1, 0, false, '', 1.5, 'lots', [8000], { n: 1 }, true, 1e300]) {
        const r = await call(px.sock, msg({ max_tokens: cap }));
        assert.strictEqual(r.status, 400, `${JSON.stringify(cap)}`);
        assert.match(r.body, /max_tokens/);
    }
    assert.strictEqual(fake.log().length, 0, 'nothing was forwarded');
    assert.deepStrictEqual(px.ledger(), [], 'nothing in the ledger: the model\'s own error');
    assert.strictEqual((await call(px.sock, msg({ max_tokens: 8000 }))).status, 200);
    assert.strictEqual((await call(px.sock, { ...msg(), max_tokens: undefined })).status, 200); // no cap at all is fine
    px.stop(); fake.stop();
});

test('proxy: an upstream stream cut mid-way ends the client\'s reply at once and is an upstream error, not the model\'s', async () => {
    const fake = await startFake('p-cutstream', { steps: [{ cutStream: true }, { text: 'ok' }], byCall: true });
    const px = await startProxy('p-cutstream', fake);
    const t0 = Date.now();
    const seen = await new Promise((resolve) => {
        const data = Buffer.from(JSON.stringify(msg()));
        const ev = [];
        const req = require('http').request({ socketPath: px.sock, method: 'POST', path: '/v1/messages', headers: { 'content-type': 'application/json', 'content-length': data.length } }, (res) => {
            ev.push(`status ${res.statusCode}`);
            res.on('data', () => {});
            res.on('end', () => ev.push('end'));
            res.on('aborted', () => ev.push('aborted'));
            res.on('error', () => ev.push('error'));
            res.on('close', () => { ev.push('close'); clearTimeout(timer); resolve(ev); });
        });
        req.on('error', () => ev.push('req-error'));
        const timer = setTimeout(() => { req.destroy(); resolve(ev.concat('still waiting')); }, 3000);
        req.end(data);
    });
    assert.ok(!seen.includes('still waiting'), `the client waited: ${seen}`);
    assert.ok(Date.now() - t0 < 2500, `the client's reply ended after ${Date.now() - t0} ms`);
    assert.ok(!seen.includes('end'), `a cut reply must not look complete: ${seen}`);
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['request', 'upstream-error']);
    assert.strictEqual(l[0].partial, true);
    assert.ok(l[0].estimate && l[0].estimate.output > 0, 'the cut stream is estimated');
    assert.deepStrictEqual([l[1].status, l[1].code], [200, 'stream_cut']);
    // the next request that goes through is a `retry` line, as after any upstream error
    assert.strictEqual((await call(px.sock, msg())).status, 200);
    assert.deepStrictEqual(px.ledger().map((x) => x.type), ['request', 'upstream-error', 'retry', 'request']);
    px.stop(); fake.stop();
});

test('neutral lanes: BB_CLAUDE_UPSTREAM sets the Messages protocol\'s upstream only, BB_CODEX_UPSTREAM the Responses protocol\'s', () => {
    // neutral-turn.js reads its lane's folder when it is loaded, so it is loaded in a child, as laneLogin does
    const code = `const nt = require(${JSON.stringify(path.join(LANES, 'lib', 'neutral-turn.js'))});
        const E = { BB_CLAUDE_UPSTREAM: 'unix:/claude', BB_CODEX_UPSTREAM: 'unix:/openai' };
        const cfg = { upstream: 'https://from-settings' }, ln = { upstream: 'https://from-lane' };
        console.log(JSON.stringify([nt.upstreamFor('anthropic', E, cfg, ln), nt.upstreamFor(undefined, E, cfg, ln), nt.upstreamFor('responses', E, cfg, ln),
            nt.upstreamFor('responses', { BB_CLAUDE_UPSTREAM: 'unix:/claude' }, cfg, ln), nt.upstreamFor('anthropic', { BB_CODEX_UPSTREAM: 'unix:/openai' }, {}, ln)]));`;
    const dir = path.join(LANES, 'api-key', 'neutral-openai');
    const env = { PATH: process.env.PATH, BB_LANE_DIR: dir, BB_LANE: 'api-key/neutral-openai', BB_MODEL: 'gpt-6.3-astra', BB_LEDGER: '/dev/null', BB_LOG: '/dev/null', BB_STATE: os.tmpdir() };
    const r = spawnSync(process.execPath, ['-e', code], { encoding: 'utf8', env });
    assert.strictEqual(r.status, 0, r.stderr);
    // the Messages protocol takes the Claude variable (also when the lane names none), the Responses protocol the OpenAI one,
    // and a variable of the other protocol is ignored: the settings, then the lane's file, decide
    assert.deepStrictEqual(JSON.parse(r.stdout), ['unix:/claude', 'unix:/claude', 'unix:/openai', 'https://from-settings', 'https://from-lane']);
});

test('proxy: the zero, false and empty output caps are refused like a negative one, in both protocols', () => {
    for (const [name, field] of [['anthropic', 'max_tokens'], ['responses', 'max_output_tokens']]) {
        const why = (v) => proxy.badCap(proxy.PROTOCOLS[name].describe({ [field]: v }).maxTokens);
        for (const bad of [0, false, '', -1, 1.5, 'lots', [8000], true]) assert.ok(why(bad), `${name}: ${JSON.stringify(bad)} is refused`);
        for (const ok of [undefined, null, 1, 8000]) assert.strictEqual(why(ok), null, `${name}: ${JSON.stringify(ok)} is allowed`);
    }
});

test('proxy: a string cut to 200 characters never splits a surrogate pair, and a lone surrogate is replaced: the ledger stays readable', async () => {
    const fake = await startFake('p-emoji', { steps: [{ text: 'a' }], byCall: true });
    const px = await startProxy('p-emoji', fake, { model: 'claude-haiku-5-5' });
    const pair = '\u{1F600}';
    // the pair starts at character 199 of the "tool …" note, and of the model name
    assert.strictEqual((await call(px.sock, msg({ tools: [tool('a'.repeat(194) + pair + 'b'.repeat(80))] }))).status, 400);
    assert.strictEqual((await call(px.sock, msg({ model: 'm'.repeat(199) + pair + 'n'.repeat(80) }))).status, 400);
    assert.strictEqual((await call(px.sock, msg({ tools: [tool('x\ud83dy')] }))).status, 400); // a lone high surrogate, nothing to cut
    assert.strictEqual((await call(px.sock, msg({ tools: [tool('x\ude00y')] }))).status, 400); // a lone low one
    const raw = fs.readFileSync(path.join(px.dir, 'ledger.jsonl'), 'utf8');
    assert.ok(!/\\ud[89a-f][0-9a-f]{2}/i.test(raw), `an escaped surrogate is in the ledger: ${raw.slice(0, 400)}`);
    assert.ok(!/\\ud[89a-f][0-9a-f]{2}/i.test(fs.readFileSync(path.join(px.dir, 'proxy.log'), 'utf8')), 'nor in the log');
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['blocked', 'off-model', 'blocked', 'blocked']);
    assert.ok(l[0].why.includes('a'.repeat(190)) && /…\[\+\d+ chars\]$/.test(l[0].why));
    assert.match(l[1].model, /^m{199}…\[\+82 chars\]$/); // 281 characters: the pair is left out whole, not cut through
    assert.match(l[2].why, /x�y/);
    px.stop(); fake.stop();
});

const nap = (ms) => new Promise((r) => setTimeout(r, ms));

test('proxy: an upstream stream that is cut while the ledger can\'t be written still ends the client\'s reply', async () => {
    const fake = await startFake('p-r2', { steps: [{ delayMs: 600, cutStream: true }], byCall: true });
    const px = await startProxy('p-r2', fake);
    const led = path.join(px.dir, 'ledger.jsonl');
    const t0 = Date.now();
    const ended = new Promise((resolve) => {
        const data = Buffer.from(JSON.stringify(msg()));
        const rq = require('http').request({ socketPath: px.sock, method: 'POST', path: '/v1/messages', headers: { 'content-type': 'application/json', 'content-length': data.length } }, (res) => {
            res.on('data', () => {}); res.on('error', () => {});
            res.on('close', () => resolve('closed'));
        });
        rq.on('error', () => resolve('closed'));
        setTimeout(() => { rq.destroy(); resolve('still waiting'); }, 3500);
        rq.end(data);
    });
    await nap(300); // forwarded, not answered yet
    fs.rmSync(led); fs.mkdirSync(led); // every write to the ledger now fails
    assert.strictEqual(await ended, 'closed', 'the client was left waiting');
    assert.ok(Date.now() - t0 < 3000, `the reply ended after ${Date.now() - t0} ms`);
    assert.strictEqual(px.child.exitCode, null, 'the proxy is still up');
    const log = fs.readFileSync(path.join(px.dir, 'proxy.log'), 'utf8');
    assert.match(log, /could not handle the request/, 'the failed write is in the log');
    px.stop(); fake.stop();
});

/** A short folder with a unix socket for an upstream the test plays itself (the fake is not slow or silent enough). */
const silentUpstream = async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'bb-up-'));
    const sock = path.join(dir, 'u.sock');
    const st = { open: 0, max: 0, total: 0, sock };
    const server = require('http').createServer((req, res) => {
        st.open++; st.total++; st.max = Math.max(st.max, st.open);
        req.resume();
        res.on('close', () => { st.open--; }); // it never answers
    });
    await new Promise((r) => server.listen(sock, r));
    st.stop = () => { server.close(); server.closeAllConnections(); fs.rmSync(dir, { recursive: true, force: true }); };
    return st;
};
const leaveAfter = (sock, pathName, body, ms) => new Promise((resolve) => {
    const data = Buffer.from(JSON.stringify(body));
    const rq = require('http').request({ socketPath: sock, method: 'POST', path: pathName, headers: { 'content-type': 'application/json', 'content-length': data.length, 'x-api-key': 'x', 'anthropic-version': '2023-06-01' } });
    rq.on('error', () => {});
    rq.end(data);
    setTimeout(() => { rq.destroy(); resolve(); }, ms);
});
test('proxy: a request the box hung up on before the provider answered is stopped upstream, and its prompt is charged', async () => {
    const up = await silentUpstream();
    const px = await startProxy('p-gone', { sock: up.sock }, { args: ['--max-pending', '2'] });
    test.after(() => { px.stop(); up.stop(); }); // also when an assertion below fails: the silent upstream would hold the run open
    // 12 count requests that each leave after 60 ms: with the cap at 2, they were all open upstream at once (the
    // proxy let go of a request when the box left, not when its work ended)
    for (let i = 0; i < 12; i++) await leaveAfter(px.sock, '/v1/messages/count_tokens', { model: 'claude-haiku-5-5', messages: [{ role: 'user', content: 'hi' }] }, 60);
    // and 3 that reserve money and reach the provider
    for (let i = 0; i < 3; i++) await leaveAfter(px.sock, '/v1/messages', msg(), 60);
    await nap(300);
    assert.strictEqual(up.total, 15, 'none was refused: each one ended before the next came');
    assert.strictEqual(up.open, 0, `${up.open} requests are still open at the provider (at most ${up.max} at once)`);
    assert.ok(up.max <= 2, `${up.max} were open at once, over the cap of 2`);
    // the three that reached the provider are charged as a stream the proxy cut itself: the prompt as estimated
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['request', 'request', 'request'], JSON.stringify(l));
    assert.ok(l.every((x) => x.partial === true && x.usage === 'missing' && x.estimate && x.estimate.input > 0), JSON.stringify(l[0]));
    // the box leaving is not the provider failing
    assert.ok(!l.some((x) => x.type === 'upstream-error' || x.type === 'retry'));
});

test('proxy: one run\'s log has a byte budget, the lines a box can make in the ledger have a count, and the money lines go on', async () => {
    const http = require('http');
    const fake = await startFake('p-flood', { steps: [{ text: 'a' }], byCall: true });
    const px = await startProxy('p-flood', fake, { args: ['--max-log-bytes', '30000'] });
    const plog = path.join(px.dir, 'proxy.log');
    const run = async (n, conc, one) => { let i = 0; await Promise.all(Array.from({ length: conc }, async () => { while (i < n) { i++; await one(); } })); };
    const get = () => new Promise((resolve) => { const r = http.get({ socketPath: px.sock, path: '/x' }, (res) => { res.resume(); res.on('end', resolve); }); r.on('error', resolve); });
    await run(1500, 8, get);
    const size = fs.statSync(plog).size;
    assert.ok(size <= 30000, `the log is ${size} bytes after 1500 bad requests`);
    const lines = fs.readFileSync(plog, 'utf8').split('\n').filter(Boolean).map((x) => JSON.parse(x));
    assert.strictEqual(lines[0].event, 'up');
    const last = lines[lines.length - 1];
    assert.strictEqual(last.event, 'log-full');
    assert.strictEqual(lines.filter((x) => x.event === 'log-full').length, 1);
    // 250 requests with a tool off the list: each is a `blocked` line the model's side may make
    await run(250, 4, () => call(px.sock, msg({ tools: [tool('Nope')] })));
    const l = px.ledger();
    const blocked = l.filter((x) => x.type === 'blocked');
    assert.ok(blocked.length >= 100 && blocked.length <= 101, `${blocked.length} blocked lines`);
    assert.match(blocked[0].why, /Nope/, 'the first lines say what the tool was');
    assert.strictEqual(blocked[blocked.length - 1].capped, true);
    assert.ok(fs.statSync(plog).size <= 30000, 'the log stays under its budget');
    // with the log full and the box's lines capped, a request that costs money is counted all the same
    assert.strictEqual((await call(px.sock, msg())).status, 200);
    const req = px.ledger().filter((x) => x.type === 'request');
    assert.strictEqual(req.length, 1);
    assert.ok(req[0].tokens.output > 0 && !req[0].partial);
    px.stop(); fake.stop();
});

test('after the tests: the test login is in no file the proxies or the fake wrote', () => {
    assert.deepStrictEqual(tokenHits(TMP), []);
});
