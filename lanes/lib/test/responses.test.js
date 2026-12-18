'use strict';
// The shared proxy with the Responses API (lanes/lib/proxy.js --protocol responses, lanes/lib/responses.js) and what the
// Codex lanes give the box (lanes/lib/codex-turn.js): the model a response reports, one model per side, tools Codex has
// no business with (also inside `additional_tools`), a compressed body, the box's config with a placeholder and no
// login, and the tool log. Against the FAKE upstream (lanes/lib/test/fake-responses.js) with the api-key lane's login:
// no model, no network, no OpenAI call, and a random test key.
// Run: node --test lanes/lib/test/      (tests/codex_lane.rs runs it under cargo test)
const test = require('node:test');
const assert = require('node:assert');
const path = require('path');
const fs = require('fs');
const http = require('http');
const { ROOT, TMP, TOKEN, startFake, startProxy, call } = require('./helpers');
const responses = require('../responses');
const turn = (() => { process.env.BB_LANE_DIR = path.join(ROOT, 'lanes/api-key/codex'); return require('../codex-turn'); })();

const AUTH = path.join(ROOT, 'lanes/api-key/codex/auth.js');
const MODEL = 'gpt-6.3-astra';

/** The api-key lane's login: the key on one line, mode 600. */
function keyLogin(name) {
    const dir = path.join(TMP, 'logins', name);
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    const file = path.join(dir, 'key');
    fs.writeFileSync(file, `${TOKEN}\n`, { mode: 0o600 });
    return { dir, file };
}

const tools = (extra = []) => [{ type: 'namespace', name: 'functions', description: '', tools: [{ type: 'custom', name: 'exec', description: 'x' }, { type: 'function', name: 'wait', description: 'x', parameters: { type: 'object' } }, ...extra] }];
const body = (extra = {}) => Object.assign({
    model: MODEL, stream: true, store: false, reasoning: { effort: 'high', context: 'all_turns' }, tools: [],
    input: [{ type: 'additional_tools', id: 'at_1', role: 'developer', tools: tools() }, { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'hi' }] }],
}, extra);
const post = (sock, b, headers = {}) => call(sock, b, { pathName: '/responses', headers: Object.assign({ authorization: 'Bearer bb1-placeholder-not-a-login' }, headers) });
const fakeOf = (name, steps, extra = {}) => startFake(name, Object.assign({ model: null, steps }, extra), 'fake-responses.js');
const proxyOf = (name, fake, login, extra = {}) => startProxy(name, fake, Object.assign({ auth: AUTH, tokenFile: login.file, protocol: 'responses', model: MODEL, prices: '2026-12-17.json',
    tools: 'exec,wait,exec_command,write_stdin,apply_patch,functions,request_user_input_async,send_message_to_user_async,message_user' }, extra));

test('responses: the model the response reports is the openai-model header, so a reroute shows in the ledger', async () => {
    const login = keyLogin('reroute');
    const fake = await fakeOf('reroute', [{ text: 'ok', model: 'gpt-5.2' }]);
    const px = await proxyOf('reroute', fake, login);
    assert.strictEqual((await post(px.sock, body())).status, 200);
    const req = px.ledger().find((x) => x.type === 'request');
    assert.deepStrictEqual([req.model, req.modelReported], [MODEL, 'gpt-5.2']);
    px.stop(); fake.stop();
});

test("responses: Codex's compaction request is marked in the ledger, and the others are not", async () => {
    const login = keyLogin('compaction');
    const fake = await fakeOf('compaction', [{ text: 'a' }, { text: 'b' }], { summary: 'the summary' });
    const px = await proxyOf('compaction', fake, login);
    assert.strictEqual((await post(px.sock, body())).status, 200);
    const prompt = { type: 'message', role: 'user', content: [{ type: 'input_text', text: `${responses.COMPACTION_PROMPT} Create a handoff summary.` }] };
    const b = body();
    b.input.push(prompt);
    assert.strictEqual((await post(px.sock, b)).status, 200);
    assert.deepStrictEqual(px.ledger().filter((x) => x.type === 'request').map((x) => x.compaction), [undefined, true]);
    assert.deepStrictEqual(fake.log().map((x) => x.compaction), [false, true], 'the fake answered it as a compaction too');
    px.stop(); fake.stop();
});

test('responses: a request for another model is refused (off-model), and nothing reaches the upstream', async () => {
    const login = keyLogin('offmodel');
    const fake = await fakeOf('offmodel', [{ text: 'a' }]);
    const px = await proxyOf('offmodel', fake, login);
    const r = await post(px.sock, body({ model: 'gpt-6-luna' }));
    assert.strictEqual(r.status, 400);
    assert.match(r.body, /runs gpt-6\.3-astra only \(asked: gpt-6-luna\)/);
    assert.strictEqual(fake.log().length, 0);
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => [x.type, x.model]), [['off-model', 'gpt-6-luna']]);
    assert.strictEqual((await post(px.sock, body())).status, 200, 'its own model still goes through');
    px.stop(); fake.stop();
});

test('responses: provider-side tools, MCP and tools off the list are refused, in the tools and inside additional_tools', async () => {
    assert.match(responses.refuseBody({ tools: [{ type: 'web_search', name: 'web_search' }] }, null), /provider-side.*web_search/);
    assert.match(responses.refuseBody(body({ tools: [{ type: 'image_generation' }] }), null), /image_generation/);
    assert.match(responses.refuseBody({ input: [{ type: 'additional_tools', tools: tools([{ type: 'mcp', name: 'x', server_label: 'y' }]) }] }, null), /mcp/);
    assert.match(responses.refuseBody(body({ input: [{ type: 'additional_tools', tools: [{ type: 'namespace', name: 'collaboration', tools: [{ type: 'function', name: 'spawn_agent' }] }] }] }), ['exec', 'functions', 'collaboration']), /collaboration\.spawn_agent is not on the lane's list/);
    assert.strictEqual(responses.refuseBody(body(), ['exec', 'wait', 'functions']), null);
    assert.strictEqual(responses.refuseBody({ tools: [{ type: 'function', name: 'exec_command' }, { type: 'custom', name: 'apply_patch' }, { type: 'local_shell' }] }, ['exec_command', 'apply_patch']), null);
    const login = keyLogin('tools');
    const fake = await fakeOf('tools', [{ text: 'a' }]);
    const px = await proxyOf('tools', fake, login);
    let r = await post(px.sock, body({ tools: [{ type: 'web_search' }] }));
    assert.strictEqual(r.status, 400);
    assert.match(r.body, /provider-side/);
    r = await post(px.sock, body({ input: [{ type: 'additional_tools', tools: [{ type: 'namespace', name: 'collaboration', tools: [{ type: 'function', name: 'spawn_agent' }] }] }] }));
    assert.strictEqual(r.status, 400);
    r = await call(px.sock, body(), { pathName: '/models' }); // not a model endpoint
    assert.strictEqual(r.status, 404);
    assert.strictEqual(fake.log().length, 0, 'nothing was forwarded');
    assert.deepStrictEqual(px.ledger().map((x) => x.type), ['blocked', 'blocked']); // the model's side (review #7): no infra, no void
    px.stop(); fake.stop();
});

test('responses: a compressed body is read for the checks and forwarded as it came', async () => {
    const zlib = require('zlib');
    const raw = zlib.gzipSync(Buffer.from(JSON.stringify(body())));
    assert.strictEqual(responses.parseBody(raw, 'gzip').model, MODEL);
    assert.throws(() => responses.parseBody(Buffer.from('x'), 'weird'), /content-encoding weird/);
});

test('the box is given a config with a placeholder bearer and the side\'s model and effort, and no login of any kind', () => {
    const c = turn.config(MODEL, 'high');
    assert.match(c, /^model = "gpt-6\.3-astra"$/m);
    assert.match(c, /^model_reasoning_effort = "high"$/m);
    assert.match(c, /^base_url = "http:\/\/127\.0\.0\.1:8377"$/m);
    assert.match(c, /^experimental_bearer_token = "bb1-placeholder-not-a-login"$/m);
    assert.match(c, /^supports_websockets = false$/m);
    assert.match(c, /^web_search = "disabled"$/m);
    assert.match(c, /^sandbox_mode = "danger-full-access"$/m);
    for (const f of turn.FEATURES_OFF) assert.match(c, new RegExp(`^${f} = false$`, 'm'));
    assert.ok(!/Bearer|access_token|refresh_token|account_id|chatgpt-account|sk-[A-Za-z0-9]|auth\.json|OPENAI_API_KEY/.test(c), c);
    assert.strictEqual(turn.effortFor('high'), 'high');
    assert.strictEqual(turn.effortFor('xhigh'), 'xhigh');
    assert.strictEqual(turn.effortFor('turbo'), null);
    assert.strictEqual(turn.effortFor(undefined), null);
});

test('the tool log: a command or a file change is a line when it is done, with when it started and ended', () => {
    assert.strictEqual(turn.unwrap("/usr/bin/bash -lc 'echo hi && ls'"), 'echo hi && ls');
    assert.strictEqual(turn.unwrap("/usr/bin/bash -lc 'echo it'\\''s'"), "echo it's");
    assert.strictEqual(turn.unwrap('ls'), 'ls');
    const log = turn.toolLog();
    const cmd = { id: 'item_1', type: 'command_execution', command: "/usr/bin/bash -lc 'arena check'", status: 'in_progress' };
    assert.deepStrictEqual(log.on({ type: 'item.started', item: cmd }, 'T1'), []);
    assert.deepStrictEqual(log.on({ type: 'item.completed', item: Object.assign({}, cmd, { status: 'completed', exit_code: 0 }) }, 'T2'),
        [{ type: 'tool_use', name: 'Bash', input: { command: 'arena check' }, s: 'T1', t: 'T2' }]);
    // code mode: the `exec` tool call around the command is not a line
    assert.deepStrictEqual(log.on({ type: 'item.started', item: { id: 'item_0', type: 'tool_call', tool: 'exec' } }, 'T0'), []);
    assert.deepStrictEqual(log.on({ type: 'item.completed', item: { id: 'item_0', type: 'tool_call', tool: 'exec' } }, 'T3'), []);
    const fc = { id: 'item_2', type: 'file_change', status: 'in_progress', changes: [{ path: '/work/tank.js', kind: 'update' }, { path: '/work/notes/round-1.md', kind: 'add' }] };
    assert.deepStrictEqual(log.on({ type: 'item.started', item: fc }, 'T4'), []);
    const done = log.on({ type: 'item.completed', item: Object.assign({}, fc, { status: 'completed' }) }, 'T5');
    assert.deepStrictEqual(done.map((x) => [x.name, x.input.file_path, x.s, x.t, x.is_error]), [['Edit', '/work/tank.js', 'T4', 'T5', undefined], ['Write', '/work/notes/round-1.md', 'T4', 'T5', undefined]]);
    const failed = log.on({ type: 'item.completed', item: Object.assign({}, fc, { id: 'item_3', status: 'failed' }) }, 'T6');
    assert.deepStrictEqual(failed.map((x) => [x.is_error, x.s, x.t]), [[true, undefined, 'T6'], [true, undefined, 'T6']], 'a completed item with no start has no s');
    assert.deepStrictEqual(log.on({ type: 'item.completed', item: { id: 'item_4', type: 'agent_message', text: 'x' } }, 'T7'), []);
    assert.deepStrictEqual(log.end(), []);
    // a command the cut ended: printed at the end, with its start and no end
    log.on({ type: 'item.started', item: Object.assign({}, cmd, { id: 'item_5', command: "/usr/bin/bash -lc 'arena series --vs hunter'" }) }, 'T8');
    log.on({ type: 'item.started', item: Object.assign({}, fc, { id: 'item_6' }) }, 'T9');
    assert.deepStrictEqual(log.end(), [{ type: 'tool_use', name: 'Bash', input: { command: 'arena series --vs hunter' }, s: 'T8' }]);
    assert.deepStrictEqual(log.end(), []);
});

test("Codex's compaction request is told from the others by its last input, the CLI's own prompt", () => {
    const user = (text) => ({ type: 'message', role: 'user', content: [{ type: 'input_text', text }] });
    const prompt = `${responses.COMPACTION_PROMPT} Create a handoff summary for another LLM that will resume the task.`;
    assert.strictEqual(responses.isCompaction({ input: [user('do the thing'), user(prompt)] }), true);
    assert.strictEqual(responses.isCompaction({ input: [user(prompt), user('do the thing')] }), false, 'only the last input');
    assert.strictEqual(responses.isCompaction({ input: [user('x'), { type: 'custom_tool_call_output', call_id: 'c', output: [{ type: 'input_text', text: prompt }] }] }), false, 'a tool output that quotes it');
    assert.strictEqual(responses.isCompaction({ input: [{ type: 'message', role: 'assistant', content: [{ type: 'output_text', text: prompt }] }] }), false, "the model's own text");
    for (const j of [{}, { input: 'text' }, { input: [] }, { input: [null] }, { input: [{ type: 'message', role: 'user', content: 'x' }] }, null]) assert.strictEqual(responses.isCompaction(j), false);
});

/** Raw bytes to the proxy's socket (any body, any headers): what a model with a shell in the box can send. */
const rawPost = (sock, buf, headers = {}, pathName = '/responses') => new Promise((resolve) => {
    const req = http.request({ socketPath: sock, method: 'POST', path: pathName, headers: Object.assign({ 'content-type': 'application/json', 'content-length': buf.length }, headers) }, (res) => {
        let b = ''; res.on('data', (d) => { b += d; }); res.on('end', () => resolve({ status: res.statusCode, body: b }));
    });
    req.on('error', (e) => resolve({ error: e.code || e.message }));
    req.end(buf);
});

test('responses: a failed stream is the provider failing (not the model\'s own error), and a 401 or 403 is our login: infra', async () => {
    const login = keyLogin('failures');
    const fake = await fakeOf('failures', [
        { failed: { code: 'context_length_exceeded', message: 'too long' } }, { failed: { code: 'server_error', message: 'boom' } },
        { status: 401, body: { error: { message: 'bad key' } } }, { status: 403, body: { error: { message: 'no access' } } }, { text: 'ok' },
    ], { byCall: true });
    const px = await proxyOf('failures', fake, login);
    for (const want of [200, 200, 401, 403, 200]) assert.strictEqual((await post(px.sock, body())).status, want);
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => x.type), ['request', 'request', 'upstream-error', 'retry', 'infra', 'infra', 'request']);
    assert.deepStrictEqual([l[0].streamError, l[0].usage], ['too long', 'missing'], 'the model\'s own error: a request line only');
    assert.deepStrictEqual([l[2].status, l[2].code, l[2].what], [200, 'server_error', 'boom']);
    assert.match(l[4].what, /refused the benchmark's login \(401: bad key\)/);
    assert.match(l[5].what, /\(403: no access\)/);
    assert.strictEqual(l[6].usage, undefined, 'a request with usage is not flagged');
    px.stop(); fake.stop();
});

test('responses: a stream cut before its usage came is a request line with usage "missing" and an estimate, and the sum counts both', async () => {
    const login = keyLogin('cut');
    const fake = await fakeOf('cut', [{ text: 'first', usage: { input: 3000, cacheRead: 40000, output: 200 } }, { cut: true }], { byCall: true });
    const px = await proxyOf('cut', fake, login, { usd: 5 });
    assert.strictEqual((await post(px.sock, body())).status, 200);
    await new Promise((resolve) => {
        const data = Buffer.from(JSON.stringify(body()));
        const req = http.request({ socketPath: px.sock, method: 'POST', path: '/responses', headers: { 'content-type': 'application/json', 'content-length': data.length } }, (res) => {
            res.once('data', () => setTimeout(() => req.destroy(), 100));
        });
        req.on('error', () => {}); req.on('close', resolve); req.end(data);
    });
    for (let i = 0; i < 50 && px.ledger().length < 2; i++) await new Promise((r) => setTimeout(r, 50));
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => [x.type, x.partial, x.usage]), [['request', undefined, undefined], ['request', true, 'missing']]);
    // the estimate: the phase's last counted prompt (same split), and the 20,000 characters that streamed by / 4
    assert.deepStrictEqual(l[1].estimate, { input: 3000, cacheRead: 40000, output: 5000 });
    const prices = require('../prices');
    const P = prices.load(path.join(ROOT, 'prices', '2026-12-17.json'));
    const sum = prices.sumLedger(fs.readFileSync(path.join(px.dir, 'ledger.jsonl'), 'utf8'), (m) => prices.row(P, m));
    assert.strictEqual(sum.noUsage, 1);
    assert.strictEqual(sum.estimated, 1);
    const astra = prices.row(P, MODEL);
    const want = (3000 * astra.input + 40000 * astra.cacheRead + 5000 * astra.output) / 1e6;
    assert.ok(Math.abs(sum.estimateUsd - want) < 1e-6, `${sum.estimateUsd} vs ${want}`);
    px.stop(); fake.stop();
});

/** A request sent now, resolved with its status and when it ended (ms). */
const timed = (sock, b) => { const t0 = Date.now(); return post(sock, b).then((r) => Object.assign(r, { end: Date.now(), ms: Date.now() - t0 })); };
const proxyLog = (px) => fs.readFileSync(path.join(px.dir, 'proxy.log'), 'utf8').split('\n').filter(Boolean).map((x) => JSON.parse(x));

test('responses: requests sent together reserve money: one is held while the other could reach the limit, then goes on or is refused', async () => {
    // Each request in flight reserves its prompt (body / 4) and 8,000 output tokens: at Astra's $40/M, over $0.32.
    // Limit $0.30: a second request waits for the first. A cheap first: the second goes on after it.
    const login = keyLogin('together');
    const fake = await fakeOf('together', [{ text: 'a', delayMs: 700, usage: { input: 100, cacheRead: 0, output: 10 } }, { text: 'b', usage: { input: 100, cacheRead: 0, output: 10 } }], { byCall: true });
    const px = await proxyOf('together', fake, login, { usd: 0.3 });
    const a = timed(px.sock, body());
    await new Promise((r) => setTimeout(r, 150));
    const b = timed(px.sock, body());
    const [ra, rb] = await Promise.all([a, b]);
    assert.deepStrictEqual([ra.status, rb.status], [200, 200]);
    assert.ok(rb.end >= ra.end, 'the second request was answered after the first ended');
    const fl = fake.log();
    assert.strictEqual(fl.length, 2);
    // the fake logs the first when it answers (after its 700 ms), the second when it comes: without the hold, 550 ms before
    assert.ok(Date.parse(fl[1].t) >= Date.parse(fl[0].t), 'the upstream saw the second only once the first had ended');
    const pl = proxyLog(px);
    assert.ok(pl.some((x) => x.status === 'held' && /reserved by requests in flight/.test(x.why)), 'the hold is logged');
    assert.ok(pl.some((x) => x.status === 'unheld'));
    assert.deepStrictEqual(px.ledger().map((x) => x.type), ['request', 'request'], 'a hold writes nothing in the ledger');
    px.stop(); fake.stop();

    // A costly first ($0.40 of output): the held second is refused at the limit and never reaches the upstream.
    const fake2 = await fakeOf('together-limit', [{ text: 'a', delayMs: 700, usage: { input: 100, cacheRead: 0, output: 10000 } }, { text: 'never' }], { byCall: true });
    const px2 = await proxyOf('together-limit', fake2, login, { usd: 0.3 });
    const a2 = timed(px2.sock, body());
    await new Promise((r) => setTimeout(r, 150));
    const [ra2, rb2] = await Promise.all([a2, timed(px2.sock, body())]);
    assert.deepStrictEqual([ra2.status, rb2.status], [200, 400]);
    assert.match(rb2.body, /money limit is used up/);
    assert.strictEqual(fake2.log().length, 1, 'the upstream saw one request');
    assert.deepStrictEqual(px2.ledger().map((x) => x.type), ['request', 'limit']);
    px2.stop(); fake2.stop();
});

test('responses: a held request is refused once the runner closes the turn', async () => {
    const login = keyLogin('held-closed');
    const fake = await fakeOf('held-closed', [{ text: 'a', delayMs: 1500 }], { byCall: true });
    const px = await proxyOf('held-closed', fake, login, { usd: 0.3 });
    const a = timed(px.sock, body());
    await new Promise((r) => setTimeout(r, 150));
    const b = timed(px.sock, body());
    await new Promise((r) => setTimeout(r, 300));
    fs.writeFileSync(path.join(px.dir, 'control', 'closed'), 'the turn ended (time)');
    const rb = await b;
    assert.strictEqual(rb.status, 400);
    assert.match(rb.body, /stopped requests for this turn: the turn ended \(time\)/);
    assert.ok(rb.ms < 1300, `refused while the first was still in flight (${rb.ms} ms)`);
    assert.strictEqual((await a).status, 200);
    assert.strictEqual(fake.log().length, 1);
    px.stop(); fake.stop();
});

test('responses: at SIGTERM every request in flight writes its line, with an estimate, before the proxy exits', async () => {
    // One stream mid-way (output came, no usage yet) and one with no answer yet: both may be charged.
    const login = keyLogin('shutdown');
    const fake = await fakeOf('shutdown', [{ text: 'first', usage: { input: 2000, cacheRead: 10000, output: 100 } }, { cut: true }, { text: 'late', delayMs: 5000 }], { byCall: true });
    const px = await proxyOf('shutdown', fake, login, { usd: 5 });
    assert.strictEqual((await post(px.sock, body())).status, 200);
    const open = (b) => new Promise((resolve) => {
        const data = Buffer.from(JSON.stringify(b));
        const req = http.request({ socketPath: px.sock, method: 'POST', path: '/responses', headers: { 'content-type': 'application/json', 'content-length': data.length } }, (res) => { res.on('data', () => {}); res.on('error', () => {}); res.on('close', resolve); });
        req.on('error', resolve); req.end(data);
    });
    const streams = [open(body())];
    await new Promise((r) => setTimeout(r, 200));
    streams.push(open(body()));
    for (let i = 0; i < 40 && fake.log().length < 3; i++) await new Promise((r) => setTimeout(r, 50));
    await new Promise((r) => setTimeout(r, 100));
    const gone = new Promise((r) => px.child.on('exit', r));
    px.stop();
    await gone;
    await Promise.all(streams);
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => [x.type, x.partial || false, x.usage || null]), [['request', false, null], ['request', true, 'missing'], ['request', true, 'missing']]);
    const cut = l.slice(1).sort((x, y) => y.estimate.output - x.estimate.output);
    assert.deepStrictEqual(cut[0].estimate, { input: 2000, cacheRead: 10000, output: 5000 }, 'the stream mid-way: the last prompt and what streamed by');
    assert.deepStrictEqual(cut[1].estimate, { input: 2000, cacheRead: 10000, output: 0 }, 'no answer yet: the prompt only');
    fake.stop();
});

test('responses: a body of the wrong shape, too big or a decompression bomb gets a 400 or 413, and the proxy keeps serving', async () => {
    const zlib = require('zlib');
    const login = keyLogin('shapes');
    const fake = await fakeOf('shapes', [{ text: 'ok' }], { byCall: true });
    const px = await proxyOf('shapes', fake, login);
    const j = (x) => Buffer.from(JSON.stringify(x));
    const bad = [
        ['null', Buffer.from('null'), 400], ['a list', j([1]), 400], ['tools [null]', j({ model: MODEL, tools: [null] }), 400],
        ['input 5', j({ model: MODEL, input: 5 }), 400], ['model 5', j({ model: 5 }), 400],
        ['additional_tools [null]', j({ model: MODEL, input: [{ type: 'additional_tools', tools: [null] }] }), 400],
        ['a namespace of [3]', j({ model: MODEL, tools: [{ type: 'namespace', name: 'n', tools: [3] }] }), 400],
        ['not JSON', Buffer.from('{'), 400],
        ['over 32 MB', Buffer.alloc(33 * 1024 * 1024, 32), 413],
    ];
    for (const [what, buf, want] of bad) assert.strictEqual((await rawPost(px.sock, buf)).status, want, what);
    const bomb = zlib.gzipSync(Buffer.alloc(70 * 1024 * 1024, 32));
    assert.strictEqual((await rawPost(px.sock, bomb, { 'content-encoding': 'gzip' })).status, 400, 'a gzip body over 64 MB once open');
    assert.strictEqual(px.child.exitCode, null, 'the proxy is still up');
    assert.strictEqual((await post(px.sock, body())).status, 200, 'and serves the next request');
    assert.deepStrictEqual(px.ledger().map((x) => x.type), ['request'], 'nothing in the ledger for the bad bodies: they void nothing');
    assert.strictEqual(fake.log().length, 1, 'none of them reached the upstream');
    px.stop(); fake.stop();
});
