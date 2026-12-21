'use strict';
// The neutral harness (lanes/lib/neutral): its five tools, its loop, how a turn ends, a resume, a cut, a provider that
// fails. Against a FAKE Anthropic upstream (fake-anthropic.js) behind the real proxy: no model is called, no network is
// used. `bbn.js` runs as its own process, as in the box, with the proxy's socket as its base.
// Run: node --test lanes/lib/test/neutral.test.js
const test = require('node:test');
const assert = require('node:assert');
const cp = require('child_process');
const fs = require('fs');
const path = require('path');
const { NODE, ROOT, TMP, startFake, startProxy, readJsonl } = require('./helpers');
const texts = require('../neutral/texts');
const { Tools, cutMiddle } = require('../neutral/tools');
const version = require('../neutral/version');
const anthropic = require('../neutral/anthropic');
const responses = require('../neutral/responses');
const prices = require('../prices');

const BBN = path.join(__dirname, '..', 'neutral', 'bbn.js');
const TOOLS = texts.TOOL_NAMES.join(',');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch (e) { return false; } };
const waitFor = async (f, ms = 8000) => { const t0 = Date.now(); for (;;) { const v = f(); if (v) return v; if (Date.now() - t0 > ms) throw new Error('timed out'); await sleep(50); } };

const tc = (name, input) => ({ type: 'tool_use', name, input });
const sh = (command, extra = {}) => tc('shell', Object.assign({ command }, extra));
const step = (...blocks) => ({ blocks });

/**
 * Plays one bbn turn against the fake, through the proxy. `steps` are the fake's replies, one per request (byCall).
 * Returns the process (`child`), a promise for its end (`done`), and what it left: stdout lines, the fake's log, the ledger.
 */
async function start(name, steps, o = {}) {
    const oa = o.protocol === 'responses'; // the OpenAI lane's fake and login (the proxy speaks Responses)
    const model = oa ? 'gpt-6.3-astra' : 'claude-haiku-5-5';
    const fake = await startFake(name, Object.assign({ steps, byCall: true, logBodies: true }, oa ? { model: null } : {}, o.script || {}), oa ? 'fake-responses.js' : undefined);
    const px = await startProxy(name, fake, Object.assign({ tools: TOOLS, model, usd: o.usd || 1 },
        oa ? { auth: path.join(ROOT, 'lanes/api-key/codex/auth.js'), protocol: 'responses', prices: '2026-12-17.json' } : {}));
    const work = path.join(TMP, name, 'work');
    fs.mkdirSync(work, { recursive: true });
    for (const [f, c] of Object.entries(o.files || {})) fs.writeFileSync(path.join(work, f), c);
    const session = path.join(TMP, name, 'session.json');
    if (o.session) fs.writeFileSync(session, JSON.stringify({ format: 'bbn-session/1', messages: o.session }));
    if (o.sessionRaw) fs.writeFileSync(session, o.sessionRaw);
    const env = Object.assign({}, process.env, {
        BB_MODEL: model, BB_BBN_PROTOCOL: oa ? 'responses' : 'anthropic', BB_BBN_BASE: `unix:${px.sock}`, BB_BBN_WORK: work, BB_BBN_SESSION: session, BB_BBN_RETRY_S: '0.01',
        BB_RESUME: o.session ? '1' : '0', TMPDIR: path.join(TMP, name),
    }, o.effort === null ? {} : { BB_EFFORT: o.effort || 'medium' }, o.env || {});
    const child = cp.spawn(NODE, [BBN], { env, stdio: ['pipe', 'pipe', 'pipe'] });
    child.stdin.end(o.prompt || 'Do the task.');
    let out = '', err = '';
    child.stdout.on('data', (d) => { out += d; });
    child.stderr.on('data', (d) => { err += d; });
    const lines = () => out.split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const done = new Promise((r) => child.on('exit', (code, sig) => r({ code, sig })));
    const t0 = Date.now();
    const finish = async () => {
        const r = await done;
        const all = lines();
        const messages = []; // the session, as the lane builds it from the message lines
        for (const l of all) if (l.type === 'bbn' && l.event === 'message') messages[l.i] = l.message;
        const tool = all.filter((l) => l.type === 'tool_use');
        const end = all.find((l) => l.type === 'bbn' && l.event === 'turn-end');
        const res = Object.assign(r, { ms: Date.now() - t0, lines: all, messages, tool, end, err, work, session, fake: fake.log(), ledger: px.ledger() });
        px.stop(); fake.stop();
        return res;
    };
    return { child, done, lines, finish, work, px, fake, session };
}
const run = async (name, steps, o) => (await start(name, steps, o)).finish();
const mainReqs = (r) => r.fake.filter((x) => x.main);

test('the harness is the pinned one: lane.json holds the hash of lanes/lib/neutral (change the harness, change the pin)', () => {
    const lane = JSON.parse(fs.readFileSync(path.join(ROOT, 'lanes/api-key/neutral-claude/lane.json'), 'utf8'));
    assert.strictEqual(lane.harness.name, version.NAME);
    assert.strictEqual(lane.harness.version, version.VERSION);
    assert.strictEqual(lane.harness.sha256, version.sha256(), 'run: node lanes/lib/neutral/version.js --pin lanes/api-key/neutral-claude/lane.json');
    assert.deepStrictEqual(lane.tools, texts.TOOL_NAMES, 'the proxy lets through exactly the harness\'s five tools');
    // the folder is only code and texts: nothing else is hashed or mounted in the box
    assert.ok(fs.readdirSync(path.join(__dirname, '..', 'neutral')).every((f) => f.endsWith('.js')));
});

test('the tools: read_file, write_file and edit_file, with their errors', async () => {
    const work = path.join(TMP, 'tools-files');
    fs.mkdirSync(work, { recursive: true });
    const t = new Tools({ work, tmp: work });
    let r = await t.run('write_file', { path: 'a/b/c.txt', content: 'one\ntwo\nthree\nfour\n' }); // makes the folders
    assert.strictEqual(r.isError, false);
    assert.strictEqual(fs.readFileSync(path.join(work, 'a/b/c.txt'), 'utf8'), 'one\ntwo\nthree\nfour\n');
    r = await t.run('read_file', { path: 'a/b/c.txt' });
    assert.strictEqual(r.text, '     1\tone\n     2\ttwo\n     3\tthree\n     4\tfour');
    r = await t.run('read_file', { path: path.join(work, 'a/b/c.txt'), offset: 2, limit: 2 }); // an absolute path works
    assert.strictEqual(r.text, '     2\ttwo\n     3\tthree');
    assert.strictEqual((await t.run('read_file', { path: 'a/b/c.txt', offset: 9 })).text, texts.NO_LINES);
    r = await t.run('read_file', { path: 'nope.txt' });
    assert.deepStrictEqual([r.text, r.isError], ['No file at nope.txt.', true]);
    r = await t.run('read_file', { path: 'a' });
    assert.match(r.text, /^The arguments are not valid: a is a folder, not a file\.$/);

    r = await t.run('edit_file', { path: 'a/b/c.txt', old_text: 'two', new_text: '2' });
    assert.deepStrictEqual([r.isError, fs.readFileSync(path.join(work, 'a/b/c.txt'), 'utf8')], [false, 'one\n2\nthree\nfour\n']);
    r = await t.run('edit_file', { path: 'a/b/c.txt', old_text: 'zzz', new_text: 'x' });
    assert.deepStrictEqual([r.text, r.isError], ['old_text was not found in a/b/c.txt.', true]);
    fs.writeFileSync(path.join(work, 'm.txt'), 'x y x z x');
    r = await t.run('edit_file', { path: 'm.txt', old_text: 'x', new_text: '$&' });
    assert.deepStrictEqual([r.text, r.isError], ['old_text was found 3 times in m.txt. Give more context, or set replace_all.', true]);
    assert.strictEqual(fs.readFileSync(path.join(work, 'm.txt'), 'utf8'), 'x y x z x', 'an edit that is refused changes nothing');
    r = await t.run('edit_file', { path: 'm.txt', old_text: 'x', new_text: '$&', replace_all: true }); // $ is not a pattern here
    assert.strictEqual(r.isError, false);
    assert.strictEqual(fs.readFileSync(path.join(work, 'm.txt'), 'utf8'), '$& y $& z $&');
    r = await t.run('edit_file', { path: 'gone.txt', old_text: 'a', new_text: 'b' });
    assert.strictEqual(r.text, 'No file at gone.txt.');

    // unknown tool, and arguments of the wrong shape
    r = await t.run('web_search', { q: 1 });
    assert.deepStrictEqual([r.text, r.isError], ['There is no tool named web_search. The tools are shell, read_file, write_file, edit_file and end_turn.', true]);
    for (const [name, args, why] of [['shell', {}, 'command must be a string'], ['shell', { command: 'ls', timeout_s: 'x' }, 'timeout_s must be a number'], ['shell', { command: 'ls', timeout_s: 0 }, 'timeout_s must be more than 0'],
        ['read_file', { path: 'a', offset: 0 }, 'offset must be 1 or more'], ['write_file', { path: 'a' }, 'content must be a string'], ['edit_file', { path: 'a', old_text: '', new_text: 'b' }, 'old_text is empty'],
        ['edit_file', { path: 'a', old_text: 'b', new_text: 'b' }, 'old_text and new_text are the same'], ['shell', 'ls', 'the arguments are not an object']]) {
        r = await t.run(name, args);
        assert.deepStrictEqual([r.text, r.isError], [`The arguments are not valid: ${why}.`, true], `${name} ${JSON.stringify(args)}`);
    }
    // the tool log: the names the sheet's classifiers know, the paths as /work-style absolute
    assert.deepStrictEqual(t.logLine('shell', { command: 'ls' }), { name: 'Bash', input: { command: 'ls' } });
    assert.deepStrictEqual(t.logLine('edit_file', { path: 'tank.js' }), { name: 'Edit', input: { file_path: path.join(work, 'tank.js') } });
    assert.strictEqual(t.logLine('end_turn', {}), null);
});

test('the tools: shell returns the exit code and both streams, cuts the middle of 30,000+ characters, and stops a long command with its children', async () => {
    const work = path.join(TMP, 'tools-shell');
    fs.mkdirSync(work, { recursive: true });
    const t = new Tools({ work, tmp: work, env: Object.assign({}, process.env, { BB_BBN_SECRET: 'x', BB_MODEL: 'm', BB_ARENA_SOCKET: '/run/arena/arena.sock' }) });
    let r = await t.run('shell', { command: 'echo out; echo err >&2; pwd' });
    assert.strictEqual(r.text, `exit code: 0\nout\nerr\n${fs.realpathSync(work)}\n`, 'runs in the work folder');
    assert.strictEqual(r.isError, false);
    r = await t.run('shell', { command: 'echo bad; exit 3' });
    assert.deepStrictEqual([r.text, r.isError], ['exit code: 3\nbad\n', true]);
    r = await t.run('shell', { command: 'echo "[$BB_BBN_SECRET$BB_MODEL] $BB_ARENA_SOCKET"' });
    assert.match(r.text, /\[\] \/run\/arena\/arena\.sock/, 'the harness\'s and the lane\'s settings are not in a command\'s environment, the arena\'s socket is');

    // a 30k cut: the first and the last 15,000 characters, and the mark between
    r = await t.run('shell', { command: 'head -c 100000 /dev/zero | tr "\\0" a; printf END' });
    const body = r.text.slice('exit code: 0\n'.length);
    assert.match(body, /^a{15000}\n\[\.\.\. \d+ characters cut \.\.\.\]\na+END$/);
    const n = +/\[\.\.\. (\d+) characters cut/.exec(body)[1];
    assert.strictEqual(n, 100003 - 30000, 'the mark counts the characters cut');
    assert.strictEqual(cutMiddle('x'.repeat(30000)), 'x'.repeat(30000), 'exactly the cap is not cut');
    assert.match(cutMiddle('x'.repeat(30001)), /\[\.\.\. 1 characters cut \.\.\.\]/);

    // a command past its time: SIGTERM to its whole process group, the output so far, an error
    const pidFile = path.join(work, 'pids');
    const t0 = Date.now();
    r = await t.run('shell', { command: `echo before; sleep 300 & echo $! > ${pidFile}; sleep 300`, timeout_s: 1 });
    assert.ok(Date.now() - t0 < 4000, `stopped at its time (${Date.now() - t0} ms)`);
    assert.deepStrictEqual([r.text, r.isError], ['The command ran for 1 s and was stopped.\nbefore\n', true]);
    const child = +fs.readFileSync(pidFile, 'utf8');
    await waitFor(() => !alive(child), 3000); // the child of the command is gone too

    // a command that ignores SIGTERM is killed 5 s later (SIGKILL)
    const t1 = Date.now();
    r = await t.run('shell', { command: 'trap "" TERM; while :; do sleep 0.1; done', timeout_s: 1 });
    assert.ok(Date.now() - t1 >= 1000 && r.isError, 'stopped');
    await t.killAll();
});

test('the tools: `cmd > f 2>&1 &` returns at once, the job goes on, and the end of the turn stops it', async () => {
    const work = path.join(TMP, 'tools-bg');
    fs.mkdirSync(work, { recursive: true });
    const t = new Tools({ work, tmp: work });
    const t0 = Date.now();
    const r = await t.run('shell', { command: '(sleep 0.8; echo late) > job.txt 2>&1 & echo started', timeout_s: 30 });
    assert.ok(Date.now() - t0 < 700, `returned at once (${Date.now() - t0} ms)`);
    assert.strictEqual(r.text, 'exit code: 0\nstarted\n');
    await waitFor(() => fs.existsSync(path.join(work, 'job.txt')) && fs.readFileSync(path.join(work, 'job.txt'), 'utf8') === 'late\n', 3000); // it kept running
    // a job still running at the end is stopped with the turn
    await t.run('shell', { command: 'sleep 300 > /dev/null 2>&1 & echo $! > job.pid' });
    const pid = +fs.readFileSync(path.join(work, 'job.pid'), 'utf8');
    assert.ok(alive(pid));
    await t.killAll();
    await waitFor(() => !alive(pid), 2000);
});

test('the loop: every tool is called, end_turn ends the turn at once, and the request is the harness\'s own', async () => {
    const r = await run('loop-all', [
        { blocks: [{ type: 'thinking', thinking: 'plan', signature: 'SIG-1' }, { type: 'text', text: 'Start.' },
            tc('write_file', { path: 'tank.js', content: 'let n = 1;\nlet m = 2;\n' }), sh('echo hi'), tc('read_file', { path: 'tank.js' }),
            tc('edit_file', { path: 'tank.js', old_text: 'n = 1', new_text: 'n = 5' }), tc('edit_file', { path: 'tank.js', old_text: 'zzz', new_text: 'q' }), sh('false')] },
        { blocks: [tc('end_turn', {}), sh('echo not-run > after.txt')] },
    ], { files: { 'keep.txt': 'kept' } });
    assert.strictEqual(r.code, 0, r.err);
    assert.strictEqual(fs.readFileSync(path.join(r.work, 'tank.js'), 'utf8'), 'let n = 5;\nlet m = 2;\n');
    assert.ok(!fs.existsSync(path.join(r.work, 'after.txt')), 'a call after end_turn in the same reply is not run');
    assert.strictEqual(fs.readFileSync(path.join(r.work, 'keep.txt'), 'utf8'), 'kept');
    assert.strictEqual(r.end.ended, 'end_turn');
    assert.strictEqual(r.end.requests, 2);
    assert.strictEqual(mainReqs(r).length, 2);
    // the ledger: one request line per call, at the model and effort asked, with the thinking the harness sent
    const reqs = r.ledger.filter((x) => x.type === 'request');
    assert.strictEqual(reqs.length, 2);
    assert.ok(reqs.every((x) => x.model === 'claude-haiku-5-5' && x.effort === 'medium' && x.thinkingSent === 'adaptive' && x.maxTokens === 64000));
    assert.deepStrictEqual(r.ledger.filter((x) => x.type !== 'request'), []);
    // the results of the first reply, as the second request carries them
    const second = mainReqs(r)[1].body.messages;
    assert.deepStrictEqual(second.map((m) => m.role), ['user', 'assistant', 'user']);
    const results = second[2].content;
    assert.deepStrictEqual(results.map((x) => x.type), Array(6).fill('tool_result'));
    assert.deepStrictEqual(results.map((x) => !!x.is_error), [false, false, false, false, true, true]);
    assert.match(results[0].content, /^Wrote tank\.js/);
    assert.strictEqual(results[1].content, 'exit code: 0\nhi\n');
    assert.strictEqual(results[2].content, '     1\tlet n = 1;\n     2\tlet m = 2;');
    assert.match(results[3].content, /^Edited tank\.js \(1 replacement\)/);
    assert.strictEqual(results[4].content, 'old_text was not found in tank.js.');
    assert.strictEqual(results[5].content, 'exit code: 1');
    assert.deepStrictEqual(results.map((x) => x.tool_use_id), second[1].content.filter((b) => b.type === 'tool_use').map((b) => b.id));
    // the tool log: one line per call, after it ran, in the names the classifiers know; end_turn has none
    assert.deepStrictEqual(r.tool.map((l) => [l.name, !!l.is_error]), [['Write', false], ['Bash', false], ['Read', false], ['Edit', false], ['Edit', true], ['Bash', true]]);
    assert.strictEqual(r.tool[0].input.file_path, path.join(r.work, 'tank.js'));
    assert.deepStrictEqual(r.tool[1].input, { command: 'echo hi' });
    // each line says when its call ended (`t`, the ledger's ISO form) and which request asked for it (`r`): six calls of one reply, one request
    assert.ok(r.tool.every((l) => /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/.test(l.t) && l.r === 1), JSON.stringify(r.tool));
    assert.ok(r.tool.every((l, i) => i === 0 || l.t >= r.tool[i - 1].t), 'in the order the calls ran');
    assert.ok(Math.abs(Date.parse(r.tool[0].t) - Date.now()) < 60000);
});

test('the tool log\'s `t` and `r` follow the calls: a later reply has the next request number and a later time', async () => {
    const r = await run('tool-log-time', [
        { blocks: [sh('sleep 0.3')] },
        { blocks: [sh('echo two'), sh('echo three')] },
        { blocks: [tc('end_turn', {})] },
    ]);
    assert.strictEqual(r.code, 0, r.err);
    assert.deepStrictEqual(r.tool.map((l) => l.r), [1, 2, 2]);
    assert.ok(Date.parse(r.tool[1].t) >= Date.parse(r.tool[0].t), r.tool.map((l) => l.t).join(' '));
});

test('the request: the fixed texts, five plain tools, adaptive thinking and the effort, cache points on the system prompt and the last message', async () => {
    const r = await run('req-shape', [{ tool: 'end_turn', input: {} }], { prompt: 'THE TASK TEXT' });
    const body = mainReqs(r)[0].body;
    assert.deepStrictEqual(body.system, [{ type: 'text', text: texts.SYSTEM, cache_control: { type: 'ephemeral' } }]);
    assert.deepStrictEqual(body.tools.map((t) => t.name), texts.TOOL_NAMES);
    assert.deepStrictEqual(body.tools, texts.TOOLS.map((t) => ({ name: t.name, description: t.description, input_schema: t.parameters })), 'one text for every provider: the adapter changes only the format');
    assert.deepStrictEqual(body.thinking, { type: 'adaptive' });
    assert.deepStrictEqual(body.output_config, { effort: 'medium' });
    assert.strictEqual(body.max_tokens, 64000);
    assert.strictEqual(body.stream, true);
    for (const k of ['temperature', 'top_p', 'top_k']) assert.ok(!(k in body), `no ${k}`);
    assert.deepStrictEqual(body.messages, [{ role: 'user', content: [{ type: 'text', text: 'THE TASK TEXT', cache_control: { type: 'ephemeral' } }] }]);
    assert.strictEqual(mainReqs(r)[0].betaHeader, anthropic.BETAS.join(','));
    assert.strictEqual(mainReqs(r)[0].authOk, true);
    // the session itself holds no cache point
    assert.deepStrictEqual(r.messages[0], { role: 'user', content: 'THE TASK TEXT' });
    // no model name, vendor, date or scoring word in any text the harness adds
    const all = [texts.SYSTEM, texts.NUDGE, texts.CONTINUE, texts.NOT_RUN, texts.ENDED, texts.NO_LINES, JSON.stringify(texts.TOOLS), JSON.stringify(texts.ERRORS.unknownTool('x'))].join('\n');
    assert.strictEqual(/claude|anthropic|openai|gpt|opus|sonnet|haiku|fable|minimax|battle|bench|score|rating|2026|2027/i.exec(all), null);
    // without an effort, none is sent
    const r2 = await run('req-no-effort', [{ tool: 'end_turn', input: {} }], { effort: null });
    assert.ok(!('output_config' in mainReqs(r2)[0].body));
});

test('a reply with no tool call gets one nudge; a second one in a row ends the turn, and a tool call in between starts the count again', async () => {
    let r = await run('nudge-1', [{ text: 'Next I will run the series.' }, { text: 'Done.' }]);
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'no-tool-reply');
    assert.strictEqual(mainReqs(r).length, 2);
    const last = mainReqs(r)[1].body.messages;
    assert.deepStrictEqual(last.map((m) => m.role), ['user', 'assistant', 'user']);
    assert.strictEqual(last[2].content[0].text, texts.NUDGE);
    // text, nudge, a tool call, text, nudge again, text: ended
    r = await run('nudge-2', [{ text: 'a' }, step(sh('echo x')), { text: 'b' }, { text: 'c' }]);
    assert.strictEqual(r.end.ended, 'no-tool-reply');
    assert.strictEqual(mainReqs(r).length, 4);
    const users = mainReqs(r)[3].body.messages.filter((m) => m.role === 'user').map((m) => (typeof m.content === 'string' ? m.content : m.content.map((b) => b.text || '[result]').join('')));
    assert.deepStrictEqual(users, ['Do the task.', texts.NUDGE, '[result]', texts.NUDGE]);
});

test('a reply cut by the output cap gets the fixed continue text, and a tool call cut in the middle is dropped', async () => {
    const r = await run('max-tokens', [
        { blocks: [{ type: 'text', text: 'Part of a long reply' }], stopReason: 'max_tokens' },
        { blocks: [sh('echo ok'), { type: 'tool_use', name: 'write_file', input: { path: 'big.txt', content: 'x'.repeat(40) }, cut: true }], stopReason: 'max_tokens' },
        { tool: 'end_turn', input: {} },
    ]);
    assert.strictEqual(r.end.ended, 'end_turn');
    const q = mainReqs(r);
    assert.strictEqual(q.length, 3);
    assert.strictEqual(q[1].body.messages[2].content[0].text, texts.CONTINUE);
    // the second reply: the complete call ran, the cut one is not in the session, and the continue text follows the result
    const third = q[2].body.messages;
    assert.deepStrictEqual(third[3].content.map((b) => b.type), ['tool_use']);
    assert.deepStrictEqual(third[4].content.map((b) => b.type), ['tool_result', 'text']);
    assert.strictEqual(third[4].content[1].text, texts.CONTINUE);
    assert.ok(!fs.existsSync(path.join(r.work, 'big.txt')));
    assert.strictEqual(r.ledger.filter((x) => x.type === 'max-tokens').length, 2, 'the proxy counted both');
});

test('SIGINT in the middle of a request ends the turn within 5 s, and the work stays', async () => {
    const s = await start('sigint-request', [{ blocks: [tc('write_file', { path: 'tank.js', content: 'kept' })] }, { text: 'slow', delayMs: 60000 }]);
    await waitFor(() => s.lines().some((l) => l.type === 'tool_use'));
    await sleep(500); // the second request is on its way
    const t0 = Date.now();
    s.child.kill('SIGINT');
    const r = await s.finish();
    assert.ok(Date.now() - t0 < 5000, `ended ${Date.now() - t0} ms after SIGINT`);
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'cut');
    assert.strictEqual(fs.readFileSync(path.join(r.work, 'tank.js'), 'utf8'), 'kept');
    // the session is closed: every tool call has its result
    assert.deepStrictEqual(r.messages.map((m) => m.role), ['user', 'assistant', 'user']);
});

test('SIGINT in the middle of a command stops it and its children within 5 s, and the turn ends', async () => {
    const work = path.join(TMP, 'sigint-command', 'work');
    const s = await start('sigint-command', [{ blocks: [tc('write_file', { path: 'tank.js', content: 'kept' }), sh('sleep 300 & echo $! > child.pid; touch started; sleep 300')] }, { tool: 'end_turn', input: {} }]);
    await waitFor(() => fs.existsSync(path.join(work, 'started')));
    const t0 = Date.now();
    s.child.kill('SIGINT');
    const r = await s.finish();
    assert.ok(Date.now() - t0 < 5000, `ended ${Date.now() - t0} ms after SIGINT`);
    assert.strictEqual(r.end.ended, 'cut');
    assert.strictEqual(mainReqs(r).length, 1, 'no new request after the cut');
    assert.strictEqual(fs.readFileSync(path.join(r.work, 'tank.js'), 'utf8'), 'kept');
    assert.ok(!alive(+fs.readFileSync(path.join(work, 'child.pid'), 'utf8')), 'the command\'s child is gone');
    const res = r.messages[2].content;
    assert.deepStrictEqual(res.map((x) => x.content.split('\n')[0]), [res[0].content.split('\n')[0], texts.ERRORS.stoppedAtEnd]);
    assert.deepStrictEqual(r.tool.map((l) => [l.name, !!l.is_error]), [['Write', false], ['Bash', true]]);
});

test('a resume sends the old messages back as they were, thinking blocks with their signatures, then the new prompt', async () => {
    const think = { type: 'thinking', thinking: 'let me think', signature: 'SIGNATURE-ABC' };
    const first = await run('resume-1', [{ blocks: [think, { type: 'redacted_thinking', data: 'REDACTED-DATA' }, sh('echo one')] }, { blocks: [think, tc('end_turn', {})] }], { prompt: 'THE BUILD PROMPT' });
    assert.strictEqual(first.end.ended, 'end_turn');
    assert.deepStrictEqual(first.messages[1].content[0], think, 'the session keeps the thinking block as the provider sent it');
    const second = await run('resume-2', [{ tool: 'end_turn', input: {} }], { session: first.messages, prompt: 'THE BREAK PROMPT' });
    assert.strictEqual(second.code, 0);
    assert.ok(second.lines.find((l) => l.event === 'start').resumed);
    const sent = mainReqs(second)[0].body.messages;
    // everything of the first turn, unchanged (the cache point is on the last message only), then the break message
    assert.strictEqual(sent.length, first.messages.length + 1, 'the end_turn result closed the first turn; then the break message');
    for (let i = 0; i < first.messages.length; i++) assert.deepStrictEqual(sent[i], first.messages[i], `message ${i}`);
    assert.deepStrictEqual(sent[1].content[0], think);
    assert.deepStrictEqual(sent[1].content[1], { type: 'redacted_thinking', data: 'REDACTED-DATA' });
    assert.deepStrictEqual(sent[sent.length - 1].content, [{ type: 'text', text: 'THE BREAK PROMPT', cache_control: { type: 'ephemeral' } }]);
    // the message lines of the second turn continue the numbering, so the lane can append them
    const idx = second.lines.filter((l) => l.event === 'message').map((l) => l.i);
    assert.strictEqual(idx[0], first.messages.length);
    // a session that ends with a tool call nobody answered (a cut turn) is closed with the fixed text before the prompt
    const open = first.messages.slice(0, 2);
    const third = await run('resume-3', [{ tool: 'end_turn', input: {} }], { session: open, prompt: 'AGAIN' });
    const s3 = mainReqs(third)[0].body.messages;
    assert.strictEqual(s3.length, 4);
    const fix = s3[2].content.filter((b) => b.type === 'tool_result');
    assert.deepStrictEqual(fix.map((b) => [b.content, b.is_error]), [[texts.NOT_RUN, true]]);
    assert.strictEqual(s3[3].content[0].text, 'AGAIN');
    // a resume with no session file starts a new one; a file that isn't a session is our side failing
    const none = await run('resume-4', [{ tool: 'end_turn', input: {} }], { env: { BB_RESUME: '1' }, prompt: 'FRESH' });
    assert.strictEqual(none.code, 0);
    assert.strictEqual(mainReqs(none)[0].body.messages.length, 1);
    const bad = await run('resume-5', [{ tool: 'end_turn', input: {} }], { env: { BB_RESUME: '1' }, sessionRaw: '{"nope": 1}' });
    assert.strictEqual(bad.code, 75);
    assert.match(JSON.stringify(bad.lines), /the session can't be read/);
    assert.strictEqual(mainReqs(bad).length, 0, 'nothing was asked of the model');
});

test('a provider that fails 5 times in a row is a retry each time, and one more ends the turn as our side failing (75)', async () => {
    const fail = { status: 529, body: { type: 'error', error: { type: 'overloaded_error', message: 'busy' } } };
    let r = await run('fail-6', Array(8).fill(fail));
    assert.strictEqual(r.code, 75);
    assert.strictEqual(r.end.ended, 'infra');
    assert.strictEqual(mainReqs(r).length, 6, 'the first try and five retries');
    assert.strictEqual(r.ledger.filter((x) => x.type === 'upstream-error').length, 6);
    assert.strictEqual(r.lines.filter((l) => l.event === 'retry').length, 6);
    // a provider that recovers: the turn goes on, and nothing is lost
    r = await run('fail-recover', [fail, { status: 429 }, { tool: 'end_turn', input: {} }]);
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'end_turn');
    assert.strictEqual(r.ledger.filter((x) => x.type === 'request').length, 1);
    assert.deepStrictEqual(r.messages.map((m) => m.role), ['user', 'assistant', 'user'], 'a failed request leaves nothing in the session');
    // an error inside a 200 stream is the provider failing too (and a context that is too long is the request's own)
    r = await run('fail-sse', [{ sseError: { type: 'overloaded_error', message: 'busy' } }, { tool: 'end_turn', input: {} }]);
    assert.strictEqual(r.end.ended, 'end_turn');
    assert.strictEqual(mainReqs(r).length, 2);
    r = await run('fail-own', [{ sseError: { type: 'invalid_request_error', message: 'prompt is too long' } }, { tool: 'end_turn', input: {} }]);
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'request-refused');
    assert.strictEqual(mainReqs(r).length, 1);
});

test('the money limit and the proxy\'s refusals end the turn; a refused login is our side failing', async () => {
    // a ledger whose limit is reached after the first request: the proxy refuses, and the turn ends (exit 0: the runner reads the ledger)
    const r = await run('limit', [step(sh('echo a')), step(sh('echo b')), { tool: 'end_turn', input: {} }], { usd: 0.0001 });
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'limit');
    assert.deepStrictEqual(r.ledger.map((x) => x.type), ['request', 'limit']);
    // the fake refusing the login: the proxy writes an infra line, and bbn ends with 75
    const bad = await run('login', [{ tool: 'end_turn', input: {} }], { script: { tokenSha256: 'not-the-token' } });
    assert.strictEqual(bad.code, 75);
    assert.ok(bad.ledger.some((x) => x.type === 'infra'));
});

test('the proxy refuses anything but the harness\'s five tools: a request with another tool name never reaches the model', async () => {
    const fake = await startFake('tools-off-list', { steps: [{ text: 'x' }], byCall: true });
    const px = await startProxy('tools-off-list', fake, { tools: TOOLS, model: 'claude-haiku-5-5' });
    const { call, msg, tool } = require('./helpers');
    assert.strictEqual((await call(px.sock, msg({ tools: texts.TOOL_NAMES.map(tool) }))).status, 200);
    assert.strictEqual((await call(px.sock, msg({ tools: [tool('shell'), tool('Bash')] }))).status, 400);
    px.stop(); fake.stop();
});

test('the lane\'s session file: line i sets message i, a half-written last line is skipped', () => {
    const dir = path.join(TMP, 'session-file');
    fs.mkdirSync(path.join(dir, 'session'), { recursive: true });
    process.env.BB_LANE_DIR = path.join(ROOT, 'lanes/api-key/neutral-claude');
    process.env.BB_STATE = dir;
    const nt = require('../neutral-turn');
    fs.writeFileSync(path.join(dir, 'session', 'messages.jsonl'), [{ i: 0, message: { role: 'user', content: 'a' } }, { i: 1, message: { role: 'assistant', content: [] } }, { i: 1, message: { role: 'assistant', content: [{ type: 'text', text: 'changed' }] } }]
        .map((x) => JSON.stringify(x)).join('\n') + '\n{"i":2,"mess');
    const m = nt.readMessages();
    assert.strictEqual(m.length, 2);
    assert.strictEqual(m[1].content[0].text, 'changed');
    assert.strictEqual(JSON.parse(nt.sessionText(m)).format, 'bbn-session/1');
});

// the version of Claude Code's request and ours: the beta flags are copied from the request Claude Code 2.1.300 made (the
// lane tests' fake log), the ones this harness needs: thinking between tool calls, the effort level, the thinking count
test('the beta flags are a subset of the ones the pinned Claude Code sends', () => {
    const known = ['interleaved-thinking-2025-05-14', 'thinking-token-count-2026-05-13', 'context-management-2025-06-27', 'prompt-caching-scope-2026-01-05', 'claude-code-20250219',
        'per-turn-control-2026-07-01', 'mid-conversation-tool-changes-2026-07-01', 'effort-2025-11-24', 'thinking-display-updates-2026-08-18'];
    assert.ok(anthropic.BETAS.every((b) => known.includes(b)));
});

// ---- the Responses adapter (OpenAI) -----------------------------------------------------------------------------------

const runOA = (name, steps, o) => run(name, steps, Object.assign({ protocol: 'responses' }, o));
const fn = (name, input) => ({ type: 'function_call', name, input });
const itemsStep = (...items) => ({ items });
const outputsOf = (req) => req.body.input.filter((x) => x.type === 'function_call_output');

/** One scripted turn in the harness's own terms, played on either protocol: a reply is { think, text, calls: [[name, input]] }. */
const SCENARIO = [
    { think: true, text: 'Start.', calls: [['write_file', { path: 'tank.js', content: 'let n = 1;\nlet m = 2;\n' }], ['shell', { command: 'echo hi' }], ['read_file', { path: 'tank.js' }],
        ['edit_file', { path: 'tank.js', old_text: 'n = 1', new_text: 'n = 5' }], ['edit_file', { path: 'tank.js', old_text: 'zzz', new_text: 'q' }], ['shell', { command: 'false' }],
        ['read_file', { path: 'nope.txt' }], ['web_search', { q: 'x' }]] },
    { text: 'Next I will run the series.', calls: [] },
    { think: true, calls: [['shell', { command: 'cd /work && cat tank.js | head -c 20; echo' }]] },
    { calls: [['end_turn', {}], ['shell', { command: 'echo not-run > after.txt' }]] },
];
const forAnthropic = (sc) => sc.map((x) => ({ blocks: [...(x.think ? [{ type: 'thinking', thinking: 'plan', signature: 'SIG-1' }] : []), ...(x.text ? [{ type: 'text', text: x.text }] : []), ...x.calls.map(([n, i]) => tc(n, i))] }));
const forResponses = (sc) => sc.map((x) => ({ items: [...(x.think ? [{ type: 'reasoning', encrypted_content: 'ENC-1' }] : []), ...(x.text ? [{ type: 'message', text: x.text }] : []), ...x.calls.map(([n, i]) => fn(n, i))] }));

test('the same scripted turn on both protocols: the same work, results, tool log, texts and tool schemas', async () => {
    const a = await run('both-a', forAnthropic(SCENARIO), { prompt: 'THE TASK TEXT' });
    const o = await runOA('both-o', forResponses(SCENARIO), { prompt: 'THE TASK TEXT' });
    for (const r of [a, o]) {
        assert.strictEqual(r.code, 0, r.err);
        assert.strictEqual(r.end.ended, 'end_turn');
        assert.strictEqual(r.end.requests, 4);
        assert.ok(!fs.existsSync(path.join(r.work, 'after.txt')), 'a call after end_turn in the same reply is not run');
    }
    assert.strictEqual(fs.readFileSync(path.join(o.work, 'tank.js'), 'utf8'), fs.readFileSync(path.join(a.work, 'tank.js'), 'utf8'));
    assert.strictEqual(fs.readFileSync(path.join(o.work, 'tank.js'), 'utf8'), 'let n = 5;\nlet m = 2;\n');
    // what the model was told: the same tool results and the same fixed texts, message for message (the session is the harness's own format)
    const tell = (r) => r.messages.map((m) => (m.role === 'user' ? (typeof m.content === 'string' ? m.content : m.content.map((b) => { const { tool_use_id, ...rest } = b; return rest; })) : m.content.filter((b) => b.type === 'tool_use').map((b) => [b.name, b.input])));
    assert.deepStrictEqual(tell(o), tell(a));
    const texts4 = o.messages.filter((m) => m.role === 'user').flatMap((m) => (typeof m.content === 'string' ? [m.content] : m.content.filter((b) => b.type === 'text').map((b) => b.text)));
    assert.deepStrictEqual(texts4, ['THE TASK TEXT', texts.NUDGE]);
    const res = o.messages[2].content;
    assert.deepStrictEqual(res.map((x) => !!x.is_error), [false, false, false, false, true, true, true, true]);
    assert.match(res[7].content, /^There is no tool named web_search\./);
    // the tool log and the ending are the same
    const timeless = (l) => { const { t, ...rest } = l; return rest; }; // the time of a call is the run's own; its request number is the same on both
    assert.deepStrictEqual(o.tool.map(timeless), a.tool.map((l) => timeless(JSON.parse(JSON.stringify(l).split(a.work).join(o.work)))));
    assert.deepStrictEqual(o.tool.map((l) => [l.name, !!l.is_error]), [['Write', false], ['Bash', false], ['Read', false], ['Edit', false], ['Edit', true], ['Bash', true], ['Read', true], ['Bash', false]]);

    // what went over the wire. The tool schemas: one text for every provider, only the format differs
    const qa = mainReqs(a)[0].body, qo = mainReqs(o)[0].body;
    const asOf = (t) => ({ name: t.name, description: t.description, schema: t.input_schema || t.parameters });
    assert.deepStrictEqual(qo.tools.map(asOf), qa.tools.map(asOf));
    assert.deepStrictEqual(qo.tools.map(asOf), texts.TOOLS.map((t) => ({ name: t.name, description: t.description, schema: t.parameters })));
    assert.ok(qo.tools.every((t) => t.type === 'function' && t.strict === false), 'function tools');
    assert.strictEqual(qo.instructions, texts.SYSTEM);
    assert.strictEqual(qa.system[0].text, texts.SYSTEM, 'the same system prompt');
    assert.deepStrictEqual(qo.input[0], { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'THE TASK TEXT' }] });
    // the results as the last request carries them: the same texts
    const lastA = mainReqs(a)[3].body.messages, lastO = mainReqs(o)[3].body.input;
    const resultsA = lastA.filter((m) => m.role === 'user').flatMap((m) => (typeof m.content === 'string' ? [] : m.content.filter((b) => b.type === 'tool_result').map((b) => b.content)));
    const resultsO = lastO.filter((x) => x.type === 'function_call_output').map((x) => x.output);
    assert.deepStrictEqual(resultsO, resultsA);
    assert.strictEqual(resultsO.length, 8 + 1, 'every call has its result, in the order given');
    assert.ok(lastO.filter((x) => x.type === 'function_call_output').every((x) => Object.keys(x).sort().join() === 'call_id,output,type'));
    // every call of a reply is answered by id, in order
    const calls = lastO.filter((x) => x.type === 'function_call').map((x) => x.call_id);
    assert.deepStrictEqual(lastO.filter((x) => x.type === 'function_call_output').map((x) => x.call_id), calls);
});

test('the Responses request: store off, encrypted reasoning back, the effort as named, the output cap, no sampling', async () => {
    const r = await runOA('oa-shape', [itemsStep(fn('end_turn', {}))], { prompt: 'T', effort: 'high' });
    const q = mainReqs(r)[0];
    const b = q.body;
    assert.deepStrictEqual(Object.keys(b).sort(), ['include', 'input', 'instructions', 'max_output_tokens', 'model', 'reasoning', 'store', 'stream', 'tool_choice', 'tools']);
    assert.strictEqual(b.store, false);
    assert.deepStrictEqual(b.include, ['reasoning.encrypted_content']);
    assert.deepStrictEqual(b.reasoning, { effort: 'high', summary: 'auto' });
    assert.strictEqual(b.max_output_tokens, 64000);
    assert.strictEqual(b.stream, true);
    assert.strictEqual(b.model, 'gpt-6.3-astra');
    assert.strictEqual(q.path, '/responses');
    assert.deepStrictEqual([q.authOk, q.authScheme, q.apiKeyHeader], [true, 'Bearer', false], 'the proxy put the login on it; the box held none');
    const reqs = r.ledger.filter((x) => x.type === 'request');
    assert.deepStrictEqual(reqs.map((x) => [x.model, x.modelReported, x.effort, x.maxTokens]), [['gpt-6.3-astra', 'gpt-6.3-astra', 'high', 64000]]);
    assert.deepStrictEqual(r.ledger.filter((x) => x.type !== 'request'), []);
    // an effort left out is left out
    const r2 = await runOA('oa-no-effort', [itemsStep(fn('end_turn', {}))], { effort: null });
    assert.deepStrictEqual(mainReqs(r2)[0].body.reasoning, { summary: 'auto' });
    // no model name, vendor or scoring word reaches the model in the OpenAI request either
    assert.strictEqual(/claude|anthropic|openai|gpt|opus|sonnet|haiku|fable|minimax|battle|bench|score|rating|2026|2027/i.exec(JSON.stringify([b.instructions, b.tools, b.input])), null);
});

test('the Responses request carries the lane\'s prompt_cache_key in every request; the Messages request never does', async () => {
    const KEY = '0b6f2c4e-5d1a-4f7b-9c3e-2a8d6e4f1b70';
    const steps = [itemsStep(fn('shell', { command: 'echo one' })), itemsStep(fn('end_turn', {}))];
    const r = await runOA('oa-cache-key', steps, { env: { BB_BBN_CACHE_KEY: KEY } });
    assert.strictEqual(r.code, 0, r.err);
    assert.deepStrictEqual(mainReqs(r).map((q) => q.body.prompt_cache_key), [KEY, KEY]);
    assert.deepStrictEqual(Object.keys(mainReqs(r)[0].body).sort(), ['include', 'input', 'instructions', 'max_output_tokens', 'model', 'prompt_cache_key', 'reasoning', 'store', 'stream', 'tool_choice', 'tools']);
    // a resume sends the key the lane gives again (the lane keeps one per side)
    const again = await runOA('oa-cache-key-resume', [itemsStep(fn('end_turn', {}))], { env: { BB_BBN_CACHE_KEY: KEY }, session: r.messages });
    assert.deepStrictEqual(mainReqs(again).map((q) => q.body.prompt_cache_key), [KEY]);
    // the key is the lane's, not the model's: it is not in a command's environment
    const env = await runOA('oa-cache-key-env', [itemsStep(fn('shell', { command: 'env' })), itemsStep(fn('end_turn', {}))], { env: { BB_BBN_CACHE_KEY: KEY } });
    const shown = outputsOf(mainReqs(env)[1]).map((x) => x.output).join('\n');
    assert.match(shown, /PATH=/);
    assert.doesNotMatch(shown, new RegExp(KEY));
    // the Messages adapter marks its cache with cache_control: a key given there is not sent
    const a = await run('an-cache-key', forAnthropic([{ calls: [['end_turn', {}]] }]), { env: { BB_BBN_CACHE_KEY: KEY } });
    assert.strictEqual(a.code, 0, a.err);
    assert.ok(!('prompt_cache_key' in mainReqs(a)[0].body));
    assert.doesNotMatch(JSON.stringify(mainReqs(a)[0].body), new RegExp(KEY));
});

test('the Responses session: reasoning items and calls go back as the provider sent them, in a resume too', async () => {
    const first = await runOA('oa-resume-1', [
        itemsStep({ type: 'reasoning', encrypted_content: 'ENC-ONE', summary: [{ type: 'summary_text', text: 'thinking' }] }, { type: 'message', text: 'Working.' }, fn('shell', { command: 'echo one' })),
        itemsStep({ type: 'reasoning', encrypted_content: 'ENC-TWO' }, fn('end_turn', {})),
    ], { prompt: 'THE BUILD PROMPT' });
    assert.strictEqual(first.end.ended, 'end_turn');
    assert.deepStrictEqual(first.messages[1].content.map((b) => b.type), ['reasoning', 'text', 'tool_use']);
    const second = mainReqs(first)[1].body.input;
    assert.deepStrictEqual(second.map((x) => x.type), ['message', 'reasoning', 'message', 'function_call', 'function_call_output']);
    assert.strictEqual(second[1].encrypted_content, 'ENC-ONE', 'the encrypted reasoning went back in the next request');
    assert.deepStrictEqual(second[1], first.messages[1].content[0].item, 'unchanged: the id and the summary too');
    assert.deepStrictEqual(second[3], first.messages[1].content[2].item);
    assert.strictEqual(second[3].call_id, first.messages[1].content[2].id);
    // a new process with the session (a break): everything of the first turn, as it was, then the break message
    const next = await runOA('oa-resume-2', [itemsStep(fn('end_turn', {}))], { session: first.messages, prompt: 'THE BREAK PROMPT' });
    assert.strictEqual(next.code, 0);
    const sent = mainReqs(next)[0].body.input;
    assert.deepStrictEqual(sent.slice(0, -1), responses.inputOf(first.messages));
    assert.deepStrictEqual(sent[sent.length - 1], { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'THE BREAK PROMPT' }] });
    assert.ok(sent.some((x) => x.type === 'reasoning' && x.encrypted_content === 'ENC-TWO'));
    // a session that ends with a call nobody answered is closed with the fixed text, as on the Messages protocol
    const open = await runOA('oa-resume-3', [itemsStep(fn('end_turn', {}))], { session: first.messages.slice(0, 2), prompt: 'AGAIN' });
    const s3 = mainReqs(open)[0].body.input;
    assert.deepStrictEqual(s3.slice(-2).map((x) => x.type), ['function_call_output', 'message']);
    assert.strictEqual(s3[s3.length - 2].output, texts.NOT_RUN);
});

test('the Responses reply cut by the output cap: the continue text, a reasoning item with nothing after it and a half call are dropped', async () => {
    const r = await runOA('oa-max', [
        { items: [{ type: 'reasoning', encrypted_content: 'ENC-CUT' }], incomplete: 'max_output_tokens' },
        { items: [{ type: 'reasoning', encrypted_content: 'ENC-OK' }, { type: 'message', text: 'Part of a long reply' }], incomplete: 'max_output_tokens' },
        { items: [fn('shell', { command: 'echo ok' }), { type: 'function_call', name: 'write_file', input: { path: 'big.txt', content: 'x'.repeat(40) }, cut: true }], incomplete: 'max_output_tokens' },
        itemsStep(fn('end_turn', {})),
    ]);
    assert.strictEqual(r.end.ended, 'end_turn');
    const q = mainReqs(r);
    assert.strictEqual(q.length, 4);
    const text = (x) => x.content[0].text;
    // the first reply was only reasoning: nothing of it is kept, and the continue text follows the prompt
    assert.deepStrictEqual(q[1].body.input.map((x) => x.type), ['message', 'message']);
    assert.strictEqual(text(q[1].body.input[1]), texts.CONTINUE);
    // the second kept its reasoning (a message follows it), then the continue text
    assert.deepStrictEqual(q[2].body.input.map((x) => x.type), ['message', 'message', 'reasoning', 'message', 'message']);
    assert.strictEqual(text(q[2].body.input[4]), texts.CONTINUE);
    // the third: the whole call ran, the cut one is not in the session, and the continue text follows the result
    assert.deepStrictEqual(q[3].body.input.slice(5).map((x) => x.type), ['function_call', 'function_call_output', 'message']);
    assert.strictEqual(text(q[3].body.input[7]), texts.CONTINUE);
    assert.ok(!fs.existsSync(path.join(r.work, 'big.txt')));
    assert.strictEqual(r.ledger.filter((x) => x.type === 'max-tokens').length, 3, 'the proxy counted all three');
});

test('Responses: a reply with no tool call is nudged once, a refusal ends the turn', async () => {
    let r = await runOA('oa-nudge', [{ text: 'Next I will run the series.' }, { text: 'Done.' }]);
    assert.strictEqual(r.end.ended, 'no-tool-reply');
    assert.strictEqual(outputsOf(mainReqs(r)[1]).length, 0);
    assert.strictEqual(mainReqs(r)[1].body.input[2].content[0].text, texts.NUDGE);
    r = await runOA('oa-refusal', [{ items: [{ type: 'message', text: 'I cannot do that.', refusal: true }] }, itemsStep(fn('end_turn', {}))]);
    assert.strictEqual(r.end.ended, 'refusal');
    assert.strictEqual(mainReqs(r).length, 1);
});

test('Responses: a failing provider is a retry (5 retries, then 75), an error inside the stream too; a request\'s own error ends the turn', async () => {
    const fail = { status: 500, body: { error: { type: 'server_error', message: 'busy' } } };
    let r = await runOA('oa-fail-6', Array(8).fill(fail));
    assert.strictEqual(r.code, 75);
    assert.strictEqual(r.end.ended, 'infra');
    assert.strictEqual(mainReqs(r).length, 6, 'the first try and five retries');
    r = await runOA('oa-fail-recover', [fail, { status: 429 }, { failed: { code: 'server_error', message: 'busy' } }, itemsStep(fn('end_turn', {}))]);
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'end_turn');
    assert.strictEqual(mainReqs(r).length, 4);
    assert.deepStrictEqual(r.messages.map((m) => m.role), ['user', 'assistant', 'user'], 'a failed request leaves nothing in the session');
    r = await runOA('oa-fail-own', [{ failed: { code: 'context_length_exceeded', message: 'too long' } }, itemsStep(fn('end_turn', {}))]);
    assert.strictEqual(r.code, 0);
    assert.strictEqual(r.end.ended, 'request-refused');
    assert.strictEqual(mainReqs(r).length, 1);
    r = await runOA('oa-cut', [{ truncated: true }, itemsStep(fn('end_turn', {}))]);
    assert.strictEqual(r.end.ended, 'end_turn', 'a stream that stops with no end is a retry');
});

test('Responses: SIGINT in the middle of a request ends the turn within 5 s', async () => {
    const s = await start('oa-sigint', [itemsStep(fn('write_file', { path: 'tank.js', content: 'kept' })), { text: 'slow', delayMs: 60000 }], { protocol: 'responses' });
    await waitFor(() => s.lines().some((l) => l.type === 'tool_use'));
    await sleep(500);
    const t0 = Date.now();
    s.child.kill('SIGINT');
    const r = await s.finish();
    assert.ok(Date.now() - t0 < 5000, `ended ${Date.now() - t0} ms after SIGINT`);
    assert.deepStrictEqual([r.code, r.end.ended], [0, 'cut']);
    assert.strictEqual(fs.readFileSync(path.join(r.work, 'tank.js'), 'utf8'), 'kept');
});

// ---- the lanes: the pin, the models, the effort -----------------------------------------------------------------------------

const LANES = [['api-key', 'neutral-claude'], ['api-key', 'neutral-openai'], ['plan', 'neutral-minimax']];
const laneDir = (kind, name) => path.join(ROOT, 'lanes', kind, name);
const readLane = (kind, name) => JSON.parse(fs.readFileSync(path.join(laneDir(kind, name), 'lane.json'), 'utf8'));
const present = LANES.filter(([k, n]) => fs.existsSync(path.join(laneDir(k, n), 'lane.json'))); // plan lanes are private: a public copy has none

test('every neutral lane pins the same harness, lets exactly the five tools through, and has an effort level for each of its models and a price', () => {
    assert.ok(present.length >= 2);
    const P = prices.load(path.join(ROOT, 'prices', '2026-12-21.json'));
    for (const [k, n] of present) {
        const lane = readLane(k, n);
        assert.deepStrictEqual([lane.harness.name, lane.harness.version, lane.harness.sha256], [version.NAME, version.VERSION, version.sha256()], `${n}: node lanes/lib/neutral/version.js --pin lanes/*/neutral-*/lane.json`);
        assert.strictEqual(lane.harness.key, `${version.NAME}-${version.VERSION}`, `${n}: the cell key splits bbn 1 from bbn 2 (a change to the prompt, tools or caps is a new player)`);
        assert.deepStrictEqual(lane.tools, texts.TOOL_NAMES, n);
        assert.ok(['anthropic', 'responses'].includes(lane.protocol), n);
        assert.deepStrictEqual(Object.keys(lane.effort_map).sort(), lane.models.slice().sort(), `${n}: an effort_map entry per model`);
        for (const m of lane.models) {
            assert.ok(prices.row(P, m), `${n}: ${m} has a price row`);
            assert.ok(Object.values(lane.effort_map[m]).every((v) => typeof v === 'string' && v), `${n}: ${m}: a level maps to a level the provider names`);
        }
    }
    const oa = readLane('api-key', 'neutral-openai');
    assert.deepStrictEqual([oa.protocol, oa.upstream], ['responses', 'https://api.openai.com/v1']);
    if (present.some(([, n]) => n === 'neutral-minimax')) {
        const mm = readLane('plan', 'neutral-minimax');
        assert.deepStrictEqual([mm.protocol, mm.upstream], ['anthropic', 'https://api.minimax.io/anthropic']);
    }
});

/** Runs a lane's lane.js with the least a turn needs to get to its effort check; gives its exit code, its ledger and its log. */
function laneTurn(kind, name, model, effort, extra = {}) {
    const dir = path.join(TMP, `lane-${name}-${model}-${effort || 'none'}`);
    fs.mkdirSync(path.join(dir, 'state'), { recursive: true });
    const ledger = path.join(dir, 'ledger.jsonl'), log = path.join(dir, 'lane.log');
    fs.writeFileSync(ledger, ''); fs.writeFileSync(log, '');
    const env = Object.assign({}, process.env, {
        BB_LANE: `${kind}/${name}`, BB_LANE_DIR: laneDir(kind, name), BB_MODEL: model, BB_EFFORT: effort || '', BB_STATE: path.join(dir, 'state'), BB_LEDGER: ledger, BB_LOG: log,
        BB_SIDE: path.join(dir, 'side'), BB_PROMPT: '/dev/null', BB_LIMIT_USD: '1', BB_PHASE: 'build', BB_TURN: 'main', BB_RESUME: '0',
    }, extra);
    for (const k of ['ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'BB_MINIMAX_KEY_FILE', 'BB_CONFIG']) if (!(k in extra)) delete env[k];
    const r = cp.spawnSync(NODE, [path.join(laneDir(kind, name), 'lane.js')], { env, encoding: 'utf8', timeout: 20000 });
    return { code: r.status, infra: readJsonl(ledger).filter((x) => x.type === 'infra').map((x) => x.what), log: fs.readFileSync(log, 'utf8'), err: r.stderr };
}

test('an effort the lane does not know fails the lane (75, an infra line) and is never changed quietly; a known one gets past the check', () => {
    const cases = [['api-key', 'neutral-claude', 'claude-haiku-5-5', ['low', 'medium', 'high', 'xhigh', 'max']], ['api-key', 'neutral-openai', 'gpt-6.3-astra', ['low', 'medium', 'high', 'xhigh', 'max']],
        ['plan', 'neutral-minimax', 'MiniMax-M4', ['low', 'medium', 'high', 'xhigh', 'max']]].filter(([k, n]) => present.some(([pk, pn]) => pk === k && pn === n));
    for (const [k, n, model, levels] of cases) {
        for (const bad of ['ultra', 'minimal', 'MEDIUM', '', null]) {
            const r = laneTurn(k, n, model, bad);
            assert.strictEqual(r.code, 75, `${n} ${bad}`);
            assert.ok(r.infra.join('\n').includes(`has no effort "${bad || ''}" for ${model} (lane.json effort_map: ${levels.join(', ')})`), `${n} ${bad}: ${r.infra}`);
            assert.match(r.log, /our side failed: the lane has no effort/);
        }
        for (const ok of levels) {
            const r = laneTurn(k, n, model, ok);
            assert.strictEqual(r.code, 75);
            assert.doesNotMatch(r.infra.join('\n'), /effort/, `${n} ${ok} gets past the effort check (it stops on the missing login)`);
            assert.match(r.infra.join('\n'), /no (API )?key/);
        }
        // a model the lane has no effort levels for
        const other = laneTurn(k, n, 'some-other-model', 'high');
        assert.match(other.infra.join('\n'), /the lane has no effort_map for some-other-model/);
    }
    assert.ok(cases.length >= 2);
});

test('every MiniMax-hosted model takes xhigh on the Anthropic endpoint (its docs list low, medium, high, xhigh, max, DeepSeek-Flash too); the lane sends it as named', () => {
    if (!present.some(([, n]) => n === 'neutral-minimax')) return; // a public copy has no plan lane
    const map = readLane('plan', 'neutral-minimax').effort_map;
    for (const m of ['MiniMax-M4', 'MiniMax-M3.1-Flash', 'DeepSeek-Flash']) {
        assert.deepStrictEqual(map[m], { low: 'low', medium: 'medium', high: 'high', xhigh: 'xhigh', max: 'max' }, m);
        const r = laneTurn('plan', 'neutral-minimax', m, 'xhigh');
        assert.strictEqual(r.code, 75, m);
        assert.doesNotMatch(r.infra.join('\n'), /effort/, `${m}: xhigh gets past the effort check (it stops on the missing key)`);
    }
});

// ---- The trim and the context (N3; design 5.1, 5.3) ----

const { trim, sizeOf, isStub } = require('../neutral/trim');
const BIG = (n) => `head -c ${n} /dev/zero | tr '\\0' a`; // a command whose output is n characters
const stubOf = (n) => texts.STUB(n);

/** A conversation of `n` calls with a result each, in the session's format: result k has `size(k)` characters. */
function convo(n, size, extra = {}) {
    const messages = [{ role: 'user', content: 'THE TASK' }];
    for (let k = 0; k < n; k++) {
        messages.push({ role: 'assistant', content: [
            ...(extra.think ? [{ type: 'thinking', thinking: `plan ${k}`, signature: `SIG-${k}` }] : []),
            ...(extra.reasoning ? [{ type: 'reasoning', item: { type: 'reasoning', id: `rs_${k}`, encrypted_content: `ENC-${k}` } }] : []),
            { type: 'text', text: `reply ${k}` }, { type: 'tool_use', id: `t${k}`, name: 'shell', input: { command: `step ${k}` } }] });
        messages.push({ role: 'user', content: [{ type: 'tool_result', tool_use_id: `t${k}`, content: 'x'.repeat(size(k)) }] });
    }
    return messages;
}

test('the trim: under the line it does nothing; over it, the oldest results go first, to a stub, and the rest of the conversation is as it was', () => {
    const messages = convo(20, () => 5000, { think: true });
    const chars = sizeOf(messages);
    assert.strictEqual(trim(messages, null), null, 'no request yet');
    assert.strictEqual(trim(messages, { context: 160000, chars }), null, 'at the line is not past it');
    assert.strictEqual(trim(messages, { context: 90000, chars }), null);
    const before = JSON.parse(JSON.stringify(messages));
    // 20 results of 5,000 characters, and the request that was sent cost 1.8 tokens a character: 190k tokens
    const last = { context: Math.round(chars * 1.8), chars };
    assert.ok(last.context > 160000);
    const t = trim(messages, last);
    assert.ok(t.reached && t.after < 120000 && t.before > 160000, JSON.stringify(t));
    // the estimate: each cut character is worth the request's tokens per character, less the stub's own
    const cutEach = 5000 - stubOf(5000).length;
    assert.strictEqual(t.chars, t.results * cutEach);
    assert.strictEqual(t.after, Math.round(t.before - t.chars * (last.context / chars)));
    // the oldest first, and no more than needed: one result fewer would not have got under the line
    assert.ok(t.before - (t.results - 1) * cutEach * (last.context / chars) >= 120000);
    const stubbed = messages.flatMap((m, i) => (Array.isArray(m.content) && m.content.some((b) => b.type === 'tool_result' && isStub(b.content)) ? [i] : []));
    assert.deepStrictEqual(stubbed, Array.from({ length: t.results }, (_, k) => 2 + 2 * k), 'results 1, 2, 3 ... in order');
    assert.deepStrictEqual(t.changed, stubbed);
    assert.strictEqual(messages[2].content[0].content, stubOf(5000));
    assert.strictEqual(messages[2].content[0].tool_use_id, 't0', 'the result keeps its call');
    // nothing else changed: same messages, same blocks, the user's text, every reply, the newest 10 results
    assert.strictEqual(messages.length, before.length);
    messages.forEach((m, i) => {
        if (stubbed.includes(i)) { assert.deepStrictEqual(Object.keys(m.content[0]).sort(), Object.keys(before[i].content[0]).sort()); return; }
        assert.deepStrictEqual(m, before[i], `message ${i}`);
    });
    const results = messages.flatMap((m) => (Array.isArray(m.content) ? m.content.filter((b) => b.type === 'tool_result') : []));
    assert.ok(results.slice(-10).every((b) => b.content.length === 5000), 'the 10 newest results are never touched');
    // a second pass with the new size: under the line, nothing to do; and a result already cut is not cut again
    assert.strictEqual(trim(messages, { context: t.after, chars: sizeOf(messages) }), null);
    const again = trim(messages, { context: 200000, chars: sizeOf(messages) });
    assert.ok(again === null || again.changed.every((i) => !stubbed.includes(i)));
});

test('the trim: fewer than 11 results cannot be cut; a result no longer than its stub is left; what cannot be cut is said (reached: false)', () => {
    const few = convo(10, () => 50000);
    assert.strictEqual(trim(few, { context: 500000, chars: sizeOf(few) }), null, 'the 10 newest are protected, so with 10 there is nothing');
    const small = convo(14, (k) => (k < 3 ? 20 : 10000));
    const t = trim(small, { context: Math.round(sizeOf(small) * 2), chars: sizeOf(small) });
    assert.ok(t && !t.reached, 'everything that could be cut was, and it is still over the line');
    assert.strictEqual(t.results, 1, 'the 20-character results are shorter than their stub: left alone; of 4 eligible only result 3 is long');
    assert.strictEqual(small[2].content[0].content, 'x'.repeat(20));
    assert.strictEqual(small[8].content[0].content, stubOf(10000));
});

test('the trim: reasoning items and thinking stay with what follows them; a tool result in a block list is cut as its text', () => {
    const messages = convo(14, () => 10000, { reasoning: true });
    const reasoningBefore = JSON.stringify(messages.flatMap((m) => (Array.isArray(m.content) ? m.content.filter((b) => b.type === 'reasoning') : [])));
    const t = trim(messages, { context: 400000, chars: sizeOf(messages) });
    assert.ok(t.results >= 1);
    const reasoningAfter = JSON.stringify(messages.flatMap((m) => (Array.isArray(m.content) ? m.content.filter((b) => b.type === 'reasoning') : [])));
    assert.strictEqual(reasoningAfter, reasoningBefore);
    for (const m of messages) if (m.role === 'assistant') assert.strictEqual(m.content[0].type, 'reasoning'), assert.strictEqual(m.content[1].type, 'text');
    const blocks = [{ role: 'user', content: 'T' }, { role: 'assistant', content: [{ type: 'tool_use', id: 'a', name: 'shell', input: {} }] },
        { role: 'user', content: [{ type: 'tool_result', tool_use_id: 'a', content: [{ type: 'text', text: 'y'.repeat(5000) }], is_error: true }] }, ...convo(10, () => 100).slice(1)];
    const b = trim(blocks, { context: 400000, chars: sizeOf(blocks) });
    assert.ok(b);
    assert.match(blocks[2].content[0].content, /^\[output removed to save room: \d+ characters\]$/);
    assert.strictEqual(blocks[2].content[0].is_error, true, 'what else the block says is kept');
});

/** A turn of `n` long results with the fake's usage following the request's size; the reply after the last one ends the turn. */
const longTurn = (n, size) => [...Array.from({ length: n }, () => ({ calls: [['shell', { command: BIG(size) }]] })), { calls: [['end_turn', {}]] }];

test('a fake turn past 160k tokens gets trimmed under 120k, keeps what is protected and tells the lane; Messages', async () => {
    const r = await run('trim-a', forAnthropic(longTurn(24, 20000)), { script: { tokensPerChar: 0.5 }, usd: 50 });
    assert.strictEqual(r.code, 0, r.err);
    const reqs = mainReqs(r);
    const ctx = reqs.map((x) => x.usage.input);
    const events = r.lines.filter((l) => l.type === 'bbn' && l.event === 'trim');
    assert.ok(events.length >= 1, `a trim happened (the contexts: ${ctx.join(' ')})`);
    // a request line for every answered request, carrying its context
    const rq = r.lines.filter((l) => l.type === 'bbn' && l.event === 'request');
    assert.deepStrictEqual(rq.map((l) => l.context), ctx, 'the harness read the context from the usage the provider sent');
    // the request that followed a trim was under 120k, the one before it was past 160k
    const at = r.lines.findIndex((l) => l === events[0]);
    const n = r.lines.slice(0, at).filter((l) => l.event === 'request').length; // requests answered before the trim
    assert.ok(ctx[n - 1] > 160000, `the request before the trim: ${ctx[n - 1]}`);
    assert.ok(ctx[n] < 120000, `the request after the trim: ${ctx[n]}`);
    assert.ok(events[0].reached && events[0].before > 160000 && events[0].after < 120000);
    assert.ok(Math.abs(events[0].after - ctx[n]) < 6000, `the estimate (${events[0].after}) is near what the request then cost (${ctx[n]})`);
    // never past the line for long: the biggest context of the turn
    assert.ok(Math.max(...ctx) < 190000, `the largest context ${Math.max(...ctx)}`);
    // what the model was sent after the trim: stubs for the oldest results, the 10 newest whole, same number of messages and calls
    const sent = reqs[n].body.messages;
    const res = sent.filter((m) => m.role === 'user' && typeof m.content !== 'string').flatMap((m) => m.content.filter((b) => b.type === 'tool_result'));
    assert.strictEqual(res.length, n, 'every call still has its result');
    const cut = res.filter((b) => isStub(b.content));
    assert.strictEqual(cut.length, events[0].results);
    assert.ok(res.slice(0, cut.length).every((b) => isStub(b.content)), 'the oldest ones');
    assert.ok(res.slice(-10).every((b) => !isStub(b.content) && b.content.length > 20000 - 30));
    assert.match(cut[0].content, /^\[output removed to save room: 2\d\d\d\d characters\]$/);
    assert.match(JSON.stringify(sent[0].content), /Do the task\./);
    // the session the lane keeps is the trimmed one: its last version of a message line is the stub
    const final = r.messages.filter((m) => m.role === 'user' && typeof m.content !== 'string').flatMap((m) => m.content.filter((b) => b.type === 'tool_result'));
    assert.ok(final.filter((b) => isStub(b.content)).length >= events[0].results);
    assert.strictEqual(r.end.ended, 'end_turn');
});

test('the trim is the same on both protocols: the same results are cut, the same words are left, from the same counts', async () => {
    // scripted counts: request k reports 20,000 tokens more than the one before, so the line is crossed at the same request
    const sc = longTurn(14, 10000);
    const withUsage = (steps) => steps.map((s, k) => Object.assign({}, s, { usage: { input: 30000 + 12500 * k, cacheRead: 0, cacheWrite_5m: 0, cacheWrite_1h: 0, cacheWrite: 0 } }));
    const a = await run('trim-both-a', withUsage(forAnthropic(sc)), { usd: 50 });
    const o = await runOA('trim-both-o', withUsage(forResponses(sc)), { usd: 50 });
    for (const r of [a, o]) assert.strictEqual(r.code, 0, r.err);
    const ev = (r) => r.lines.filter((l) => l.event === 'trim').map(({ before, after, reached, results, chars }) => ({ before, after, reached, results, chars }));
    assert.ok(ev(a).length >= 1);
    assert.deepStrictEqual(ev(o), ev(a), 'the same trims, with the same numbers');
    const results = (r) => r.messages.filter((m) => m.role === 'user' && typeof m.content !== 'string').flatMap((m) => m.content.filter((b) => b.type === 'tool_result').map((b) => b.content));
    assert.deepStrictEqual(results(o), results(a));
    assert.ok(results(a).some(isStub));
    // and what each provider was sent: the stub in the tool result's place
    const lastA = mainReqs(a).pop().body.messages.filter((m) => m.role === 'user' && typeof m.content !== 'string').flatMap((m) => m.content.filter((b) => b.type === 'tool_result').map((b) => b.content));
    const lastO = outputsOf(mainReqs(o).pop()).map((x) => x.output);
    assert.deepStrictEqual(lastO, lastA);
    assert.ok(lastO.some(isStub));
});

test('the context is read from each provider\'s usage: input + cache read + cache write on Messages, input_tokens on Responses', async () => {
    const a = await run('ctx-a', [{ calls: [['shell', { command: 'echo 1' }]], }, { calls: [['end_turn', {}]] }].map((s) => forAnthropic([s])[0]).map((s, k) => Object.assign(s, { usage: [{ input: 100, cacheRead: 2000, cacheWrite_5m: 30, cacheWrite_1h: 4 }, { input: 7, cacheRead: 0, cacheWrite_5m: 0, cacheWrite_1h: 0 }][k] })));
    assert.deepStrictEqual(a.lines.filter((l) => l.event === 'request').map((l) => [l.n, l.context]), [[1, 2134], [2, 7]]);
    const o = await runOA('ctx-o', [{ calls: [['shell', { command: 'echo 1' }]], }, { calls: [['end_turn', {}]] }].map((s) => forResponses([s])[0]).map((s, k) => Object.assign(s, { usage: [{ input: 100, cacheRead: 2000 }, { input: 7, cacheRead: 0 }][k] })));
    assert.deepStrictEqual(o.lines.filter((l) => l.event === 'request').map((l) => [l.n, l.context]), [[1, 2100], [2, 7]]);
    assert.ok(a.lines.filter((l) => l.event === 'request').every((l) => l.chars > 0 && !l.estimated));
});

test('a resume starts from the context of the turn before: a break whose first request would be past the line is trimmed first', async () => {
    const messages = convo(20, () => 5000);
    const chars = sizeOf(messages);
    const r = await run('trim-resume', [{ tool: 'end_turn', input: {} }], { session: messages, prompt: 'THE BREAK', env: { BB_BBN_CONTEXT: `${Math.round(chars * 1.8)}:${chars}` } });
    assert.strictEqual(r.code, 0, r.err);
    const t = r.lines.filter((l) => l.event === 'trim');
    assert.strictEqual(t.length, 1, 'before the first request of the turn');
    assert.ok(t[0].before > 160000 && t[0].after < 120000);
    const sent = mainReqs(r)[0].body.messages;
    assert.ok(sent.some((m) => m.role === 'user' && typeof m.content !== 'string' && m.content.some((b) => b.type === 'tool_result' && isStub(b.content))));
    assert.strictEqual(sent[sent.length - 1].content[0].text, 'THE BREAK', 'the break message is the one it was');
    // with no carried count, or a bad one, nothing is trimmed (a first turn, an old session)
    const none = await run('trim-resume-2', [{ tool: 'end_turn', input: {} }], { session: messages, prompt: 'THE BREAK', env: { BB_BBN_CONTEXT: 'nonsense' } });
    assert.strictEqual(none.lines.filter((l) => l.event === 'trim').length, 0);
});

test('a stream with no token counts gets an estimate from the last count, and is said to be one', async () => {
    assert.strictEqual(anthropic.assemble().result().context, null);
    assert.strictEqual(responses.assemble().result().context, null);
    const a = anthropic.assemble();
    a.push('data: {"type":"message_start","message":{"usage":{"input_tokens":12,"cache_read_input_tokens":3000,"cache_creation_input_tokens":40,"output_tokens":1}}}\n');
    a.push('data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":0,"output_tokens":9}}\n');
    assert.strictEqual(a.result().context, 3052, 'a later 0 does not erase the count');
    // bbn with an adapter that gives no count: 4 requests, the estimate follows the conversation's size. The turn runs
    // in its own node: bbn writes its lines to stdout, and node --test sends this file's results over this process's
    // stdout, so swapping process.stdout.write here swallowed the test before this one from the report.
    const work = path.join(TMP, 'ctx-est');
    fs.mkdirSync(work, { recursive: true });
    const child = `
        const { turn } = require(process.argv[1]);
        const { Tools } = require(process.argv[2]);
        let k = 0;
        const api = { abort() {}, request: async () => ({ kind: 'ok', stopReason: 'tool_use', context: k++ === 0 ? 1000 : null, content: [{ type: 'tool_use', id: \`c\${k}\`, name: k < 3 ? 'shell' : 'end_turn', input: { command: 'echo 12345' } }] }) };
        turn({ tools: new Tools({ work: process.argv[3] }), api, prompt: 'P', messages: [], last: null }).then(() => process.stdout.write('', () => process.exit(0)));`;
    const c = cp.spawnSync(NODE, ['-e', child, BBN, path.join(__dirname, '..', 'neutral', 'tools.js'), work], { encoding: 'utf8', timeout: 20000 });
    assert.strictEqual(c.status, 0, c.stderr);
    const rq = c.stdout.split('\n').filter((l) => l.startsWith('{"type":"bbn"')).map((l) => JSON.parse(l)).filter((l) => l.event === 'request');
    assert.deepStrictEqual(rq.map((l) => !!l.estimated), [false, true, true]);
    assert.ok(rq[1].context > 1000 && rq[2].context > rq[1].context, JSON.stringify(rq));
});

test('the trim numbers sit under every lane model\'s context window (lanes/context-windows.json), and the file has every model a lane runs (the ones this copy has)', () => {
    const w = JSON.parse(fs.readFileSync(path.join(ROOT, 'lanes', 'context-windows.json'), 'utf8'));
    assert.deepStrictEqual(w.trim, { above: texts.CAPS.trimAbove, to: texts.CAPS.trimTo }, 'the file says what the harness does');
    assert.ok(texts.CAPS.trimTo < texts.CAPS.trimAbove);
    const models = new Set();
    for (const kind of ['api-key', 'plan']) {
        if (!fs.existsSync(path.join(ROOT, 'lanes', kind))) continue; // the public copy has no plan lanes
        for (const name of fs.readdirSync(path.join(ROOT, 'lanes', kind))) {
            const f = path.join(ROOT, 'lanes', kind, name, 'lane.json');
            if (!fs.existsSync(f)) continue;
            for (const m of JSON.parse(fs.readFileSync(f, 'utf8')).models || []) models.add(m);
        }
    }
    assert.ok(models.size >= 7); // the public copy has no plan lane: Claude's four and OpenAI's three
    for (const m of models) {
        assert.ok(w.models[m] && Number.isInteger(w.models[m].window) && w.models[m].source, `a window and its source for ${m}`);
        // room above the line for the reply and the results that follow it: at least a third of the window
        assert.ok(w.models[m].window >= texts.CAPS.trimAbove * 1.5, `${m}: ${w.models[m].window}`);
    }
});
