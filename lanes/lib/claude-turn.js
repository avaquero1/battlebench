'use strict';
// One turn of a Claude Code lane (lanes/README.md has the contract the runner keeps). Copied from Screeps Bench's lane
// and cut down: the runner (src/runner.rs) owns the clock, the cut, the pauses and the resumes, so each launch is one
// `claude -p` run. A lane's own lane.js calls run() with its login: lanes/api-key/claude (the user's API key) and
// lanes/plan/claude (a subscription's token). This file knows no login scheme. It:
//   1. checks the pinned CLI (lane.json cli: version and sha256) and writes lane-info.json in the lane's state folder;
//   2. starts the proxy (proxy.js) for this turn: a unix socket in BB_STATE/sock/ (or, when that path is too long for
//      a unix socket, in a short temp folder removed after the turn: sock.js), the lane's auth module and secret, the
//      phase's ledger and money limit. A proxy that can't listen fails the turn at once, with its reason;
//   3. starts `claude -p` in the model's box: its own CLAUDE_CONFIG_DIR in the side's home (/home/model/.claude), with
//      SETTINGS in it (attribution off: otherwise the CLI adds a reminder naming the model to the first message, and
//      models would not all get the same prompt), the lane's placeholder login (the real one never enters the box), ANTHROPIC_BASE_URL = the bridge to the proxy's
//      socket, design 4.2's flags; `--resume <session id>` when the runner says BB_RESUME=1. The prompt goes on
//      stdin; the stream-json output to stdout (the runner's activity);
//   4. on SIGINT (the runner's cut) sends SIGINT to the claude process inside the box, which ends the turn;
//   5. exits with claude's exit code, or 75 when our side failed (no CLI, no login, the proxy died, the provider kept
//      failing until claude gave up), or 1 with a `host-refused` line when what the side left in home/ refused the
//      settings write (the side's own failure: lanes/README.md).
// Settings: the local settings' lanes["<kind>/<name>"] (cli, upstream, and what the lane's login reads), with
// BB_CLAUDE_CLI and BB_CLAUDE_UPSTREAM over them (tests point the upstream at a fake: unix:/path).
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
/** SIGINT to the claude processes inside the box (not to bwrap: it would take the box down at once). */
function interrupt(rootPid) {
    const hit = [];
    for (const p of descendants(rootPid)) {
        if (p.comm !== 'claude') continue;
        try { process.kill(p.pid, 'SIGINT'); hit.push(p.pid); } catch (e) { /* gone */ }
    }
    return hit;
}

function cliCheck() {
    const bin = expand(E.BB_CLAUDE_CLI || laneCfg.cli);
    if (!bin) return { error: `no Claude Code CLI given (BB_CLAUDE_CLI, or lanes["${E.BB_LANE}"].cli in the local settings)` };
    if (!fs.existsSync(bin)) return { error: `no CLI at the path given (${path.basename(bin)})` };
    const sha = crypto.createHash('sha256').update(fs.readFileSync(bin)).digest('hex');
    if (lane.cli.sha256 && sha !== lane.cli.sha256) return { error: `the CLI given is not the pinned ${lane.cli.version} (sha256 ${sha.slice(0, 16)})` };
    return { bin, dir: path.dirname(bin), sha };
}

// The CLI's settings in the side's CLAUDE_CONFIG_DIR, written before every turn. Empty attribution lines: Claude Code
// then adds no attribution reminder (which names the model) to the first user message.
const SETTINGS = { attribution: { commit: '', pr: '' }, includeCoAuthoredBy: false };

const BOX_ENV = (librt, loginEnv) => [
    'CLAUDE_CONFIG_DIR=/home/model/.claude', `ANTHROPIC_BASE_URL=http://127.0.0.1:${lane.bridgePort}`, ...loginEnv,
    'CLAUDE_CODE_DISABLE_AUTO_MEMORY=1', 'CLAUDE_CODE_DISABLE_CLAUDE_MDS=1', 'DISABLE_AUTOUPDATER=1', 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1',
    'DISABLE_TELEMETRY=1', 'DISABLE_ERROR_REPORTING=1', `BB_BRIDGE_PORT=${lane.bridgePort}`, ...(librt ? ['LD_LIBRARY_PATH=/opt/claude-lib'] : []),
].flatMap((kv) => ['--env', kv]);

/**
 * The CLI's model settings for a lane that runs one model per side: its background "small fast" model, the haiku, sonnet
 * and opus defaults and the subagent model are all `model`, so the CLI asks the proxy for no other (the proxy, with
 * --model, refuses any other: `off-model`). Every lane with `oneModel` gets these here, so no lane can set the proxy's
 * rule without the CLI's settings, or the other way round.
 */
const modelEnv = (model) => [`ANTHROPIC_SMALL_FAST_MODEL=${model}`, `ANTHROPIC_DEFAULT_HAIKU_MODEL=${model}`,
    `ANTHROPIC_DEFAULT_SONNET_MODEL=${model}`, `ANTHROPIC_DEFAULT_OPUS_MODEL=${model}`, `CLAUDE_CODE_SUBAGENT_MODEL=${model}`];
/** What the box's CLI sees of the lane's login and model rule, and the proxy's arguments for that rule. */
const loginBoxEnv = (login, model) => [...login.boxEnv, ...(login.oneModel ? modelEnv(model) : [])];
const proxyModelArgs = (login, model) => (login.oneModel ? ['--model', model] : []);

function claudeArgs(resumeId) {
    const a = ['-p', '--model', E.BB_MODEL];
    if (E.BB_EFFORT) a.push('--effort', E.BB_EFFORT);
    a.push('--output-format', 'stream-json', '--verbose', '--permission-mode', 'bypassPermissions', '--tools', lane.tools.join(','), '--strict-mcp-config', '--disable-slash-commands');
    if (resumeId) a.push('--resume', resumeId);
    return a;
}

/**
 * A plan's meter, read once by the proxy's code (proxy.js --meter: the secret goes on the request and nowhere else) and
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
 * The plan's meter around a turn (a lane with `login.meter` and a key file). Before the turn the window's reading goes to the
 * ledger; a window nearly empty holds the match before any request: a `plan-limit` hold line, then it waits for the runner's
 * SIGINT. Gives true when it held (the turn must not start: exit 0). Otherwise it reads the meter again when the process exits.
 */
async function meterGate(login, upstream, lg) {
    if (!(login.meter && login.secret.file)) return false;
    const m = readMeter(login, upstream, lg, 'start');
    if (m && m.left_pct < login.meter.holdBelowLeftPct) {
        ledger({ type: 'plan-limit', hold: true, code: null, why: `the window has ${m.left_pct}% left (the lane holds below ${login.meter.holdBelowLeftPct}%)`, reset_unix: null, reset: null, claim: 'five-hour window' });
        note(`the plan's window has ${m.left_pct}% left: not starting; waiting for the runner's hold`);
        await new Promise((r) => process.on('SIGINT', r));
        return true;
    }
    process.on('exit', () => readMeter(login, upstream, lg, 'end'));
    return false;
}

/**
 * One turn. `login` is the lane's: { auth: its auth module's path, secret: {env: NAME} or {file: PATH} or {error},
 * boxEnv: ['K=placeholder', ...] (what the CLI in the box sees in place of a login), and oneModel (the proxy forwards
 * requests for BB_MODEL only, and every model setting of the CLI is BB_MODEL: modelEnv; every lane sets it), meter: {holdBelowLeftPct} (the plan's meter is read before and after the
 * turn; below that much left of the window, the turn doesn't start: a `plan-limit` hold, and the runner holds the
 * match) }.
 */
async function turn(login) {
    const fail = (what) => { ledger({ type: 'infra', what }); note(`our side failed: ${what}`); return 75; };
    // a write into home/ that what the side left there refused is the side's own failure (hostfile.js homeWriteFailed)
    const own = (e) => homeWriteFailed(e, { ledger, note, fail });
    const cli = cliCheck();
    if (cli.error) return fail(cli.error);
    if (login.secret.error) return fail(login.secret.error);
    const lg = login.secret.env ? { args: ['--token-env', login.secret.env], from: 'env' } : { args: ['--token-file', expand(login.secret.file)], from: 'file' };
    const upstream = E.BB_CLAUDE_UPSTREAM || laneCfg.upstream || lane.upstream;
    if (await meterGate(login, upstream, lg)) return 0;
    // The workbench image may lack librt, which the CLI needs: then the box gets the host's (same glibc required).
    const box = JSON.parse(fs.readFileSync(path.join(E.BB_SIDE, 'box.json'), 'utf8'));
    const librt = box.system && !fs.existsSync(path.join(box.system, 'usr', 'lib', 'librt.so.1'));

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
    const proxy = cp.spawn(process.execPath, [path.join(LIB, 'proxy.js'), '--listen', sock, '--upstream', upstream, '--auth', login.auth, ...lg.args,
        '--ledger', E.BB_LEDGER, '--limit-usd', E.BB_LIMIT_USD, '--prices', E.BB_PRICES, '--control', control, '--log', plog, '--tools', lane.tools.join(','), ...proxyModelArgs(login, E.BB_MODEL)],
    { stdio: ['ignore', out, out] });
    // The secret (when it came as a variable) went to the proxy alone: nothing started after this line gets it.
    if (login.secret.env) delete process.env[login.secret.env];
    let proxyExit = null;
    proxy.on('exit', (code) => { proxyExit = code === null ? 128 : code; });
    process.on('exit', () => { try { proxy.kill('SIGTERM'); } catch (e) { /* gone */ } });
    for (let i = 0; i < 100 && !fs.existsSync(sock) && proxyExit === null; i++) await sleep(100);
    const plogLast = (ev) => { try { return fs.readFileSync(plog, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).reverse().find((x) => x.event === ev); } catch (e) { return null; } };
    if (proxyExit === 4) return fail(`the proxy ${(plogLast('no-listen') || {}).why || 'could not listen on its socket'}`);
    if (!fs.existsSync(sock)) return fail(proxyExit === 3 ? 'the login is missing or unsafe (the lane\'s README.md)' : 'the proxy did not start');
    const up = plogLast('up') || {};

    // The CLI's version, from inside a box like the model's.
    const roCli = ['--ro-at', cli.dir, '/opt/claude', ...(librt ? ['--ro-at', '/usr/lib/librt.so.1', '/opt/claude-lib/librt.so.1'] : [])];
    const ver = cp.spawnSync(E.BB_BOX_EXE, ['box', E.BB_SIDE, ...roCli, ...(librt ? ['--env', 'LD_LIBRARY_PATH=/opt/claude-lib'] : []), '--', '/opt/claude/claude', '--version'], { encoding: 'utf8' });
    const version = (ver.stdout || '').trim().split(' ')[0] || null;
    if (lane.cli.version && version !== lane.cli.version) return fail(`the CLI says ${version}, the lane pins ${lane.cli.version}`);

    // home/ is the model's (read-write in its box): a link or a FIFO it left there is refused, never followed
    try { writeHostFile(path.join(E.BB_SIDE, 'home'), '.claude/settings.json', JSON.stringify(SETTINGS, null, 1) + '\n'); } catch (e) { return own(e); }

    const sessionFile = path.join(STATE, 'session.json');
    let resumeId = null;
    if (E.BB_RESUME === '1') {
        try { resumeId = JSON.parse(fs.readFileSync(sessionFile, 'utf8')).session_id || null; } catch (e) { /* none yet */ }
    }
    fs.writeFileSync(path.join(STATE, 'lane-info.json'), JSON.stringify({
        cli: 'claude-code', version, sha256: cli.sha.slice(0, 16), tools: lane.tools, flags: claudeArgs(null).slice(1),
        upstream: up.upstream || null, login: lg.from, loginSha256: up.tokenSha256 || null,
    }, null, 1) + '\n');

    const args = ['box', E.BB_SIDE, ...roCli, '--ro-at', sockDir, '/run/proxy', '--ro-at', path.join(LIB, 'box'), '/opt/lane', ...BOX_ENV(librt, loginBoxEnv(login, E.BB_MODEL)),
        '--', '/bin/bash', '/opt/lane/inbox.sh', ...claudeArgs(resumeId)];
    const child = cp.spawn(E.BB_BOX_EXE, args, { stdio: [fs.openSync(E.BB_PROMPT, 'r'), 'pipe', 'inherit'] });
    note(`claude ${resumeId ? `--resume ${resumeId}` : 'started'} (box pid ${child.pid}, ${E.BB_PHASE} ${E.BB_TURN})`);
    let buf = '', result = null, exit = null;
    child.stdout.on('data', (d) => {
        process.stdout.write(d);
        buf += d.toString('utf8');
        let i;
        while ((i = buf.indexOf('\n')) >= 0) {
            const line = buf.slice(0, i); buf = buf.slice(i + 1);
            let e; try { e = JSON.parse(line); } catch (err) { continue; }
            if (e.type === 'system' && e.subtype === 'init' && e.session_id) fs.writeFileSync(sessionFile, JSON.stringify({ session_id: e.session_id }) + '\n');
            if (e.type === 'result') result = { isError: !!e.is_error, subtype: e.subtype, apiErrorStatus: e.api_error_status || null };
        }
    });
    child.on('exit', (code, sig) => { exit = { code: code === null ? 128 : code, sig }; });
    let cut = false;
    process.on('SIGINT', () => {
        if (cut) return;
        cut = true;
        const hit = interrupt(child.pid);
        note(`SIGINT from the runner: SIGINT to claude ${hit.join(' ') || '(none found)'}`);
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
        if (exit) {
            note(`claude exited ${exit.code}${exit.sig ? ` (${exit.sig})` : ''}${result ? `, result ${result.subtype}${result.apiErrorStatus ? ` (API ${result.apiErrorStatus})` : ''}` : ''}`);
            const st = result && result.apiErrorStatus;
            if (!cut && exit.code !== 0 && (failedSinceOk || st === 529 || (st >= 500 && st < 600))) return fail('the provider kept failing and claude gave up');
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

module.exports = { run, expand, laneCfg, cfg, modelEnv, loginBoxEnv, proxyModelArgs, descendants, meterGate };
