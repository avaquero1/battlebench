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
    assert.deepStrictEqual(px.ledger().map((x) => x.type), ['blocked', 'infra', 'blocked', 'infra']); // a void: our settings let it through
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

test('the tool log: a command is a Bash line before it runs, a file change an Edit or Write line when it is done', () => {
    assert.strictEqual(turn.unwrap("/usr/bin/bash -lc 'echo hi && ls'"), 'echo hi && ls');
    assert.strictEqual(turn.unwrap("/usr/bin/bash -lc 'echo it'\\''s'"), "echo it's");
    assert.strictEqual(turn.unwrap('ls'), 'ls');
    const start = { type: 'item.started', item: { type: 'command_execution', command: "/usr/bin/bash -lc 'arena check'", status: 'in_progress' } };
    assert.deepStrictEqual(turn.toolLines(start), [{ type: 'tool_use', name: 'Bash', input: { command: 'arena check' } }]);
    assert.deepStrictEqual(turn.toolLines({ type: 'item.completed', item: start.item }), []);
    const fc = { type: 'item.completed', item: { type: 'file_change', status: 'completed', changes: [{ path: '/work/tank.js', kind: 'update' }, { path: '/work/notes/round-1.md', kind: 'add' }] } };
    assert.deepStrictEqual(turn.toolLines(fc).map((x) => [x.name, x.input.file_path]), [['Edit', '/work/tank.js'], ['Write', '/work/notes/round-1.md']]);
    assert.strictEqual(turn.toolLines({ type: 'item.completed', item: Object.assign({}, fc.item, { status: 'failed' }) })[0].is_error, true);
    assert.deepStrictEqual(turn.toolLines({ type: 'item.completed', item: { type: 'agent_message', text: 'x' } }), []);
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

test('responses: a stream cut before its usage came is a request line with usage "missing", and the sum counts it', async () => {
    const login = keyLogin('cut');
    const fake = await fakeOf('cut', [{ cut: true }], { byCall: true });
    const px = await proxyOf('cut', fake, login);
    await new Promise((resolve) => {
        const data = Buffer.from(JSON.stringify(body()));
        const req = http.request({ socketPath: px.sock, method: 'POST', path: '/responses', headers: { 'content-type': 'application/json', 'content-length': data.length } }, (res) => {
            res.once('data', () => setTimeout(() => req.destroy(), 100));
        });
        req.on('error', () => {}); req.on('close', resolve); req.end(data);
    });
    for (let i = 0; i < 50 && !px.ledger().length; i++) await new Promise((r) => setTimeout(r, 50));
    const l = px.ledger();
    assert.deepStrictEqual(l.map((x) => [x.type, x.partial, x.usage]), [['request', true, 'missing']]);
    const prices = require('../prices');
    const P = prices.load(path.join(ROOT, 'prices', '2026-12-17.json'));
    assert.strictEqual(prices.sumLedger(fs.readFileSync(path.join(px.dir, 'ledger.jsonl'), 'utf8'), (m) => prices.row(P, m)).noUsage, 1);
    px.stop(); fake.stop();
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
