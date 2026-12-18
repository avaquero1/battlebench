'use strict';
// One turn of a Codex lane (lanes/README.md has the contract the runner keeps). The sibling of claude-turn.js, for
// OpenAI's Codex CLI: the runner (src/runner.rs) owns the clock, the cut, the pauses and the resumes, so each launch is
// one `codex exec` run. A lane's own lane.js calls run() with its login: lanes/plan/codex (a ChatGPT plan, with a
// sign-in made once for the benchmark) and lanes/api-key/codex (an OpenAI API key). This file knows no login scheme. It:
//   1. checks the pinned CLI (lane.json cli: version and sha256 of bin/codex) and writes lane-info.json;
//   2. checks the login (the auth module's status(): a plan's sign-in must be valid for the whole match), reads the plan's
//      meter before the turn, and starts the proxy (proxy.js --protocol responses) for this turn: a unix socket in
//      BB_STATE/sock/, the lane's auth module and login file, the phase's ledger and money limit;
//   3. starts `codex exec` in the model's box. The box has no network and never holds a login: Codex's config (written
//      into the side's home before every turn, config()) makes a custom provider of the bridge to the proxy's socket,
//      with a placeholder bearer. The proxy drops it and puts the real login on the request outside the box;
//   4. on SIGINT (the runner's cut) sends SIGINT to the codex process inside the box, which ends the turn;
//   5. prints Codex's JSON events as they come and, before each completed one, one `tool_use` line per command or file
//      change, with when it started and ended (the tool log, lanes/README.md; toolLog()), and exits with codex's exit
//      code, or 75 when our side failed, or 1 with a `host-refused` line when what the side left in home/ refused the
//      config write (the side's own failure).
// The session (Codex's thread id) is kept in BB_STATE/session.json and resumed with `codex exec resume`.
// Settings: the local settings' lanes["<kind>/<name>"] (cli, upstream, login_dir, ...), with BB_CODEX_CLI and
// BB_CODEX_UPSTREAM over them (tests point the upstream at a fake: unix:/path).
const cp = require('child_process');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');

const { writeHostFile, homeWriteFailed } = require('./hostfile');
const sockets = require('./sock');

const LIB = __dirname;
const E = process.env;
const LD = E.BB_LANE_DIR;
const lane = JSON.parse(fs.readFileSync(path.join(LD, 'lane.json'), 'utf8'));
const cfg = (() => { try { return E.BB_CONFIG ? JSON.parse(fs.readFileSync(E.BB_CONFIG, 'utf8')) : {}; } catch (e) { return {}; } })();
const laneCfg = (cfg.lanes || {})[E.BB_LANE] || {};
const expand = (p) => (p && p.startsWith('~/') ? path.join(os.homedir(), p.slice(2)) : p && !path.isAbsolute(p) ? path.join(E.BB_ROOT || '.', p) : p);
const iso = () => new Date().toISOString();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ledger = (x) => fs.appendFileSync(E.BB_LEDGER, JSON.stringify(Object.assign({ t: iso() }, x)) + '\n');
const note = (m) => fs.appendFileSync(E.BB_LOG, `${iso()} ${m}\n`);
const STATE = E.BB_STATE;

// ---- processes, by pid only (never by pattern: a pattern can match the shell that runs it) -------------------------
function readStat(pid) {
    try {
        const s = fs.readFileSync(`/proc/${pid}/stat`, 'utf8');
        const close = s.lastIndexOf(')');
        const f = s.slice(close + 2).split(' ');
        return { pid, comm: s.slice(s.indexOf('(') + 1, close), state: f[0], ppid: +f[1] };
    } catch (e) { return null; }
}
function descendants(pid) {
    const ps = fs.readdirSync('/proc').filter((d) => /^\d+$/.test(d)).map((d) => readStat(+d)).filter(Boolean);
    const kids = new Map();
    for (const p of ps) { if (!kids.has(p.ppid)) kids.set(p.ppid, []); kids.get(p.ppid).push(p); }
    const out = [], q = [pid];
    while (q.length) for (const c of kids.get(q.shift()) || []) { out.push(c); q.push(c.pid); }
    return out;
}
/** SIGINT to the codex processes inside the box (not to bwrap: it would take the box down at once). */
function interrupt(rootPid) {
    const hit = [];
    for (const p of descendants(rootPid)) {
        if (p.comm !== 'codex') continue;
        try { process.kill(p.pid, 'SIGINT'); hit.push(p.pid); } catch (e) { /* gone */ }
    }
    return hit;
}

function sha256File(file) {
    const h = crypto.createHash('sha256'), fd = fs.openSync(file, 'r'), buf = Buffer.alloc(1 << 20);
    try { for (let n; (n = fs.readSync(fd, buf, 0, buf.length, null)) > 0;) h.update(buf.subarray(0, n)); } finally { fs.closeSync(fd); }
    return h.digest('hex');
}

/** The pinned CLI. Codex is a folder: bin/codex and the helpers next to it (code-mode host, ...), mounted whole. */
function cliCheck() {
    const given = expand(E.BB_CODEX_CLI || laneCfg.cli);
    if (!given) return { error: `no Codex CLI given (BB_CODEX_CLI, or lanes["${E.BB_LANE}"].cli in the local settings)` };
    if (!fs.existsSync(given)) return { error: `no CLI at the path given (${path.basename(given)})` };
    const bin = fs.realpathSync(given);
    if (path.basename(path.dirname(bin)) !== 'bin') return { error: 'the CLI given is not <install>/bin/codex' };
    const sha = sha256File(bin);
    if (lane.cli.sha256 && sha !== lane.cli.sha256) return { error: `the CLI given is not the pinned ${lane.cli.version} (sha256 ${sha.slice(0, 16)})` };
    return { bin, root: path.dirname(path.dirname(bin)), sha };
}

const BOX_ENV = () => ['CODEX_HOME=/home/model/.codex', `BB_BRIDGE_PORT=${lane.bridgePort}`].flatMap((kv) => ['--env', kv]);

/** Features Codex has that the design leaves out of the benchmark (4.2: shell and file edits only; no web, MCP, subagents, skills or memory). */
const FEATURES_OFF = ['apps', 'plugins', 'goals', 'image_generation', 'view_image', 'computer_use', 'browser_use', 'hooks', 'tool_suggest', 'memories', 'sleep_tool'];

/** The effort Codex is given for the side's effort (lane.json effort_map), or null when the lane has no mapping for it. */
const effortFor = (asked) => (lane.effort_map && lane.effort_map[asked || ''] ? lane.effort_map[asked] : null);

/**
 * The CLI's config.toml, written into the side's home before every turn. A custom provider whose base_url is the bridge
 * to the proxy and whose bearer is a placeholder (the proxy replaces it), plain HTTP streaming (no WebSocket), and
 * everything off that the design leaves out. Nothing in it is secret.
 */
function config(model, effort) {
    const q = JSON.stringify;
    return [
        '# Written by the benchmark lane before every turn (lanes/lib/codex-turn.js). Nothing here is secret.',
        `model = ${q(model)}`, 'model_provider = "bb"', `model_reasoning_effort = ${q(effort)}`,
        'approval_policy = "never"', 'sandbox_mode = "danger-full-access"', 'web_search = "disabled"', 'check_for_update_on_startup = false',
        '', '[agents]', 'enabled = false', '', '[skills]', 'include_instructions = false', '', '[analytics]', 'enabled = false', '', '[feedback]', 'enabled = false',
        '', '[features]', ...FEATURES_OFF.map((f) => `${f} = false`),
        '', '[model_providers.bb]', 'name = "Battle Bench proxy"', `base_url = "http://127.0.0.1:${lane.bridgePort}"`, 'experimental_bearer_token = "bb1-placeholder-not-a-login"',
        'wire_api = "responses"', 'supports_websockets = false', '',
    ].join('\n');
}

function codexArgs(resumeId) {
    const a = ['exec'];
    if (resumeId) a.push('resume');
    a.push('--json', '-m', E.BB_MODEL, '--dangerously-bypass-approvals-and-sandbox', '--skip-git-repo-check');
    if (resumeId) a.push(resumeId);
    a.push('-'); // the prompt is on stdin
    return a;
}

/** `/usr/bin/bash -lc 'cmd'` as Codex reports it -> cmd (the command the model wrote). */
function unwrap(command) {
    const m = /^\S*(?:ba)?sh -l?c (.*)$/s.exec(command || '');
    if (!m) return command || '';
    const s = m[1].trim();
    if (s.startsWith("'") && s.endsWith("'")) return s.slice(1, -1).replace(/'\\''/g, "'");
    if (s.startsWith('"') && s.endsWith('"')) return s.slice(1, -1);
    return s;
}

/**
 * The tool log (lanes/README.md) from Codex's events: one `tool_use` line per command or file change, printed when it is
 * done, with `s` (the ISO time Codex said it started: item.started) and `t` (the time it ended: item.completed). Codex
 * starts a command while the reply that asked for it is still streaming (seen against the fake, 2026-12-18: the command
 * ran and ended before the response did), so a call's own time is t - s, and the break story times Codex's calls by
 * these two, not by the requests (src/breaks.rs `times`). A command the turn's end cut (started, never done) is printed
 * by end(), with `s` and no `t`: counted, not timed.
 */
function toolLog() {
    const open = new Map(); // item id -> { s, line } (a command's line is made when it starts, as the model wrote it)
    const fileLines = (it) => (it.changes || []).map((c) => ({ type: 'tool_use', name: c.kind === 'add' ? 'Write' : 'Edit', input: { file_path: c.path } }));
    return {
        on(e, now = iso()) {
            const it = e.item || {};
            if (it.type !== 'command_execution' && it.type !== 'file_change') return [];
            if (e.type === 'item.started') {
                open.set(it.id, { s: now, lines: it.type === 'command_execution' ? [{ type: 'tool_use', name: 'Bash', input: { command: unwrap(it.command) } }] : fileLines(it) });
                return [];
            }
            if (e.type !== 'item.completed') return [];
            const o = open.get(it.id);
            open.delete(it.id);
            // the completed item has the command and the changes as they were done
            const lines = it.type === 'command_execution' ? [{ type: 'tool_use', name: 'Bash', input: { command: unwrap(it.command) } }] : fileLines(it);
            const failed = it.type === 'file_change' && it.status === 'failed';
            return lines.map((l) => Object.assign(l, failed ? { is_error: true } : {}, o ? { s: o.s } : {}, { t: now }));
        },
        /** The commands that started and never ended (the turn was cut): their lines, with no `t`. */
        end() {
            const out = [];
            for (const o of open.values()) if (o.lines[0] && o.lines[0].name === 'Bash') out.push(...o.lines.map((l) => Object.assign(l, { s: o.s })));
            open.clear();
            return out;
        },
    };
}

/**
 * A plan's meter, read once by the proxy's code (proxy.js --meter: the login goes on the request and nowhere else) and
 * written to the ledger as a `meter` line with `at` (start, end). Returns the reading, or null (the reason is logged).
 */
function readMeter(login, upstream, lg, at) {
    const r = cp.spawnSync(process.execPath, [path.join(LIB, 'proxy.js'), '--meter', '--upstream', upstream, '--auth', login.auth, ...lg.args], { encoding: 'utf8', timeout: 45000 });
    let m = null;
    try { m = JSON.parse((r.stdout || '').trim().split('\n').pop()); } catch (e) { /* below */ }
    if (!m || m.error) { note(`the plan's meter wasn't read (${at}): ${m ? m.error : `exit ${r.status}`}`); ledger({ type: 'meter-error', at, why: m ? m.error : `exit ${r.status}` }); return null; }
    ledger(Object.assign({ type: 'meter', at }, m, { t: m.t || iso() }));
    return m;
}

/**
 * One turn. `login` is the lane's: { auth: its auth module's path, secret: {env: NAME} or {file: PATH} or {error},
 * meter: {holdBelowLeftPct} (the plan's meter is read before and after the turn; below that much left of the window, the
 * turn doesn't start: a `plan-limit` hold, and the runner holds the match) }.
 */
async function turn(login) {
    const fail = (what) => { ledger({ type: 'infra', what }); note(`our side failed: ${what}`); return 75; };
    // a write into home/ that what the side left there refused is the side's own failure (hostfile.js homeWriteFailed)
    const own = (e) => homeWriteFailed(e, { ledger, note, fail });
    const cli = cliCheck();
    if (cli.error) return fail(cli.error);
    if (login.secret.error) return fail(login.secret.error);
    const lg = login.secret.env ? { args: ['--token-env', login.secret.env], from: 'env' } : { args: ['--token-file', expand(login.secret.file)], from: 'file' };
    const upstream = E.BB_CODEX_UPSTREAM || laneCfg.upstream || lane.upstream;
    const effort = effortFor(E.BB_EFFORT);
    if (!effort) return fail(`the lane has no Codex effort for "${E.BB_EFFORT || ''}" (lane.json effort_map: ${Object.keys(lane.effort_map || {}).join(', ')})`);
    const auth = require(path.resolve(login.auth));
    if (auth.status && login.secret.file) {
        // a sign-in that runs out during the match would end it half played: it must hold out the whole of it
        const st = auth.status(expand(login.secret.file), { minValidS: login.minValidS });
        if (!st.ok) return fail(`the benchmark login is not usable: ${st.why}`);
    }
    if (login.meter && login.secret.file) {
        // before the turn: the window's reading goes to the ledger; a window nearly empty holds the match before any request
        const m = readMeter(login, upstream, lg, 'start');
        if (m && m.left_pct < login.meter.holdBelowLeftPct) {
            ledger({ type: 'plan-limit', hold: true, code: null, why: `the window has ${m.left_pct}% left (the lane holds below ${login.meter.holdBelowLeftPct}%)`, reset_unix: null, reset: null, claim: 'five-hour window' });
            note(`the plan's window has ${m.left_pct}% left: not starting; waiting for the runner's hold`);
            await new Promise((r) => process.on('SIGINT', r));
            return 0;
        }
        process.on('exit', () => readMeter(login, upstream, lg, 'end'));
    }

    // The proxy, outside the box. Its socket folder holds the socket only (the box sees that folder as /run/proxy).
    let sk;
    try { sk = sockets.make(path.join(STATE, 'sock'), 'proxy.sock'); } catch (e) { return fail(`the proxy can't listen: ${e.message}`); }
    const sockDir = sk.dir, sock = sk.path;
    process.on('exit', () => { try { sk.remove(); } catch (e) { /* gone */ } });
    if (sk.moved) note(`the proxy's socket is in ${sockDir} (the lane's folder is too deep for a unix socket path)`);
    const control = path.join(STATE, 'control');
    fs.mkdirSync(control, { recursive: true });
    fs.rmSync(path.join(control, 'closed'), { force: true });
    fs.rmSync(sock, { force: true });
    const plog = path.join(path.dirname(E.BB_LOG), 'proxy.log');
    const out = fs.openSync(path.join(path.dirname(E.BB_LOG), 'proxy.out'), 'a');
    const proxy = cp.spawn(process.execPath, [path.join(LIB, 'proxy.js'), '--listen', sock, '--upstream', upstream, '--auth', login.auth, ...lg.args, '--protocol', 'responses',
        '--ledger', E.BB_LEDGER, '--limit-usd', E.BB_LIMIT_USD, '--prices', E.BB_PRICES, '--control', control, '--log', plog, '--tools', lane.tools.join(','), '--model', E.BB_MODEL],
    { stdio: ['ignore', out, out] });
    // The secret (when it came as a variable) went to the proxy alone: nothing started after this line gets it.
    if (login.secret.env) delete process.env[login.secret.env];
    let proxyExit = null;
    proxy.on('exit', (code) => { proxyExit = code === null ? 128 : code; });
    process.on('exit', () => { try { proxy.kill('SIGTERM'); } catch (e) { /* gone */ } });
    for (let i = 0; i < 100 && !fs.existsSync(sock) && proxyExit === null; i++) await sleep(100);
    const plogLast = (ev) => { try { return fs.readFileSync(plog, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).reverse().find((x) => x.event === ev); } catch (e) { return null; } };
    if (proxyExit === 4) return fail(`the proxy ${(plogLast('no-listen') || {}).why || 'could not listen on its socket'}`);
    if (!fs.existsSync(sock)) return fail(proxyExit === 3 ? `the login is missing or unsafe (${(plogLast('no-login') || {}).why || "the lane's README.md"})` : 'the proxy did not start');
    const up = plogLast('up') || {};

    // The CLI's version, from inside a box like the model's.
    const roCli = ['--ro-at', cli.root, '/opt/codex'];
    const ver = cp.spawnSync(E.BB_BOX_EXE, ['box', E.BB_SIDE, ...roCli, '--', '/opt/codex/bin/codex', '--version'], { encoding: 'utf8' });
    const version = ((ver.stdout || '').trim().split(' ').pop()) || null;
    if (lane.cli.version && version !== lane.cli.version) return fail(`the CLI says ${version}, the lane pins ${lane.cli.version}`);

    // home/ is the model's (read-write in its box): a link or a FIFO it left there is refused, never followed
    const conf = config(E.BB_MODEL, effort);
    try { writeHostFile(path.join(E.BB_SIDE, 'home'), '.codex/config.toml', conf); } catch (e) { return own(e); }

    const sessionFile = path.join(STATE, 'session.json');
    let resumeId = null;
    if (E.BB_RESUME === '1') {
        try { resumeId = JSON.parse(fs.readFileSync(sessionFile, 'utf8')).session_id || null; } catch (e) { /* none yet */ }
    }
    fs.writeFileSync(path.join(STATE, 'lane-info.json'), JSON.stringify({
        cli: 'codex', version, sha256: cli.sha.slice(0, 16), tools: lane.tools, flags: codexArgs(null).slice(1), effort: { asked: E.BB_EFFORT || null, sent: effort },
        config_sha256: crypto.createHash('sha256').update(conf).digest('hex').slice(0, 16), upstream: up.upstream || null, login: lg.from, loginSha256: up.tokenSha256 || null,
    }, null, 1) + '\n');

    const args = ['box', E.BB_SIDE, ...roCli, '--ro-at', sockDir, '/run/proxy', '--ro-at', path.join(LIB, 'box'), '/opt/lane', ...BOX_ENV(),
        '--', '/bin/bash', '/opt/lane/codex-inbox.sh', ...codexArgs(resumeId)];
    const child = cp.spawn(E.BB_BOX_EXE, args, { stdio: [fs.openSync(E.BB_PROMPT, 'r'), 'pipe', 'inherit'] });
    note(`codex ${resumeId ? `resume ${resumeId}` : 'started'} (box pid ${child.pid}, ${E.BB_PHASE} ${E.BB_TURN}, effort ${effort})`);
    let buf = '', failedTurn = null, exit = null, ended = false;
    const tools = toolLog();
    const take = (line) => {
        let e; try { e = JSON.parse(line); } catch (err) { process.stdout.write(line + '\n'); return; }
        for (const t of tools.on(e)) process.stdout.write(JSON.stringify(t) + '\n');
        process.stdout.write(line + '\n');
        if (e.type === 'thread.started' && e.thread_id) fs.writeFileSync(sessionFile, JSON.stringify({ session_id: e.thread_id }) + '\n');
        if (e.type === 'turn.failed') failedTurn = (e.error && e.error.message) || 'turn failed';
    };
    child.stdout.on('data', (d) => {
        buf += d.toString('utf8');
        let i;
        while ((i = buf.indexOf('\n')) >= 0) { take(buf.slice(0, i)); buf = buf.slice(i + 1); }
    });
    // the output is all read: a last line with no newline, then the commands the end of the turn cut
    child.stdout.on('end', () => {
        if (buf) take(buf);
        buf = '';
        for (const t of tools.end()) process.stdout.write(JSON.stringify(t) + '\n');
        ended = true;
    });
    let exitAt = 0;
    child.on('exit', (code, sig) => { exit = { code: code === null ? 128 : code, sig }; exitAt = Date.now(); });
    let cut = false;
    process.on('SIGINT', () => {
        if (cut) return;
        cut = true;
        const hit = interrupt(child.pid);
        note(`SIGINT from the runner: SIGINT to codex ${hit.join(' ') || '(none found)'}`);
        fs.writeFileSync(path.join(control, 'closed'), 'the turn was ended by the benchmark\n');
    });
    let failedSinceOk = false, off = 0;
    for (;;) {
        await sleep(300);
        try {
            const b = fs.readFileSync(E.BB_LEDGER);
            for (const l of b.subarray(off).toString('utf8').split('\n')) {
                let e; try { e = JSON.parse(l); } catch (err) { continue; }
                if (e.type === 'upstream-error') failedSinceOk = true;
                if (e.type === 'request') failedSinceOk = false;
            }
            off = b.length;
        } catch (e) { /* no ledger yet */ }
        if (proxyExit !== null && !exit) { interrupt(child.pid); return fail(`the proxy stopped (exit ${proxyExit})`); }
        if (exit && (ended || Date.now() - exitAt > 3000)) { // the output read to its end (a held pipe waits 3 s at most)
            note(`codex exited ${exit.code}${exit.sig ? ` (${exit.sig})` : ''}${failedTurn ? `, turn failed: ${failedTurn.slice(0, 200)}` : ''}`);
            if (!cut && exit.code !== 0 && failedSinceOk) return fail('the provider kept failing and codex gave up');
            return exit.code === 75 ? 1 : exit.code;
        }
    }
}

/** Runs a turn and exits with its code (a crash of the lane is our side failing: 75). */
function run(login) {
    turn(login).then((code) => process.exit(code)).catch((e) => {
        try { ledger({ type: 'infra', what: `the lane crashed: ${e.message}` }); } catch (err) { /* no ledger */ }
        console.error(e.stack || e);
        process.exit(75);
    });
}

module.exports = { run, expand, laneCfg, config, effortFor, unwrap, toolLog, FEATURES_OFF };
