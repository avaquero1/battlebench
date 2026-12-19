'use strict';
// One turn of a neutral lane (lanes/README.md has the contract the runner keeps; the neutral harness design, 1.2, has the plan).
// The same job as claude-turn.js, with the harness `bbn` (lib/neutral/bbn.js) in the box in place of Claude Code: the
// runner owns the clock, the cut, the pauses and the resumes, so each launch is one bbn run. A lane's own lane.js calls
// run() with its login. This file:
//   1. checks the harness (lane.json harness.sha256 is the hash of lib/neutral, version.js) and writes lane-info.json;
//   2. starts the proxy (proxy.js) for this turn, as claude-turn.js does: a unix socket, the lane's auth module and
//      secret, the phase's ledger and money limit, the model lock (--model), the tool allow-list (lane.json tools);
//   3. keeps the session outside the box. bbn prints each message of the conversation as a `message` line; this file
//      writes them to BB_STATE/session/messages.jsonl (the one copy that counts), and before a resume (BB_RESUME=1) puts
//      the session in the box (home/.bbn/session.json) through hostfile.js, which follows no links. The copy in the box is
//      read once, at bbn's start. After the turn it is compared with what was put there: a change the model made is
//      flagged (a `session-tampered` ledger line and a note) and the file is written again from the host's copy;
//   4. starts bbn in the box: the prompt on stdin, the model, the effort and the proxy's address in the environment, and on the
//      Responses protocol the side's prompt_cache_key (BB_STATE/session/cache-key: a random id made at the side's first turn
//      and kept for every later one, the build and each break; nothing in it names the user, the machine or the match);
//   5. on SIGINT (the runner's cut): SIGINT to bbn, which stops after its current request or command (a command still
//      running 2 s later is stopped) and ends the turn; the proxy refuses any later request;
//   6. exits 0 when the turn ended, or 75 when our side failed (the harness is not the pinned one, the proxy died, the
//      provider kept failing, the harness crashed), or 1 with a `host-refused` line when what the side left in home/
//      refused the session write (the side's own failure).
// The lane prints the tool log (`tool_use` lines) and bbn's own events to stdout, which the runner keeps as lane.out; the
// message lines go to the session file only.
// Settings, as claude-turn.js: the local settings' lanes["<kind>/<name>"] (upstream), with BB_CLAUDE_UPSTREAM over it on the
// Messages protocol and BB_CODEX_UPSTREAM on the Responses protocol (tests point the upstream at a fake: unix:/path).
const cp = require('child_process');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const { writeHostFile, readHostFile, removeHostFile, homeWriteFailed } = require('./hostfile');
const sockets = require('./sock');
const { expand, laneCfg, proxyModelArgs, descendants, meterGate } = require('./claude-turn');
const version = require('./neutral/version');

const LIB = __dirname;
const E = process.env;
const LD = E.BB_LANE_DIR;
const lane = JSON.parse(fs.readFileSync(path.join(LD, 'lane.json'), 'utf8'));
const iso = () => new Date().toISOString();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ledger = (x) => fs.appendFileSync(E.BB_LEDGER, JSON.stringify(Object.assign({ t: iso() }, x)) + '\n');
const note = (m) => fs.appendFileSync(E.BB_LOG, `${iso()} ${m}\n`);
const STATE = E.BB_STATE;
const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');

const SESSION_DIR = path.join(STATE, 'session');
const MESSAGES = path.join(SESSION_DIR, 'messages.jsonl');
const CONTEXT = path.join(SESSION_DIR, 'context.json'); // the last request's context and the conversation's size then: the trim's input on a resume
const IN_BOX = '.bbn/session.json';   // under the side's home/
const CACHE_KEY = path.join(SESSION_DIR, 'cache-key'); // the side's prompt_cache_key on the Responses protocol: one per side per match

/** The session's messages from the host's file: line i sets message i (a later line for the same i replaces it). */
function readMessages() {
    const out = [];
    let text = '';
    try { text = fs.readFileSync(MESSAGES, 'utf8'); } catch (e) { return out; }
    for (const l of text.split('\n')) {
        let x; try { x = JSON.parse(l); } catch (e) { continue; } // a half-written last line
        if (Number.isInteger(x.i) && x.i >= 0 && x.i <= out.length && x.message) out[x.i] = x.message;
    }
    return out;
}
/** The last request of the turn before ({ context, chars }), or null. */
function readContext() {
    try {
        const j = JSON.parse(fs.readFileSync(CONTEXT, 'utf8'));
        return Number.isInteger(j.context) && Number.isInteger(j.chars) && j.context >= 0 && j.chars > 0 ? { context: j.context, chars: j.chars } : null;
    } catch (e) { return null; }
}
/** The side's prompt_cache_key: the one kept in BB_STATE, or a new random one (kept for the side's later turns). */
function cacheKey() {
    try {
        const k = fs.readFileSync(CACHE_KEY, 'utf8').trim();
        if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(k)) return k;
    } catch (e) { /* the side's first turn */ }
    const k = crypto.randomUUID();
    fs.writeFileSync(CACHE_KEY, k + '\n');
    return k;
}
const sessionText = (messages) => JSON.stringify({ format: 'bbn-session/1', messages }) + '\n';

/** SIGINT to bbn inside the box (not to bwrap: it would take the box down at once). Found by its command line. */
function interrupt(rootPid) {
    const hit = [];
    for (const p of descendants(rootPid)) {
        let cmd = '';
        try { cmd = fs.readFileSync(`/proc/${p.pid}/cmdline`, 'utf8'); } catch (e) { continue; }
        if (!cmd.split('\0').includes('/opt/bbn/bbn.js')) continue;
        try { process.kill(p.pid, 'SIGINT'); hit.push(p.pid); } catch (e) { /* gone */ }
    }
    return hit;
}

function harnessCheck() {
    const sum = version.sha256(path.join(LIB, 'neutral'));
    const pin = lane.harness || {};
    if (pin.version !== version.VERSION || (pin.sha256 && pin.sha256 !== sum)) {
        return { error: `the harness is not the pinned one (lane.json: ${pin.name} ${pin.version} ${(pin.sha256 || '').slice(0, 12)}; lib/neutral: ${version.NAME} ${version.VERSION} ${sum.slice(0, 12)})` };
    }
    return { sum };
}

/**
 * The provider's own level for the side's effort, from lane.json `effort_map` (model -> asked level -> sent level; `"*"` is
 * for a model not listed; a level sent as null is no level: the request carries none). A level the map doesn't have is
 * never changed quietly: it is `{ error }` and the turn fails (design 4).
 */
function effortFor(model, asked) {
    const maps = lane.effort_map;
    const map = maps && (Object.prototype.hasOwnProperty.call(maps, model) ? maps[model] : maps['*']);
    if (!map) return { error: `the lane has no effort_map for ${model} (lane.json)` };
    const a = asked || '';
    if (!Object.prototype.hasOwnProperty.call(map, a)) return { error: `the lane has no effort "${a}" for ${model} (lane.json effort_map: ${Object.keys(map).map((k) => k || 'none').join(', ')})` };
    return { sent: map[a] };
}

/** Where the lane's proxy forwards: a test's override for the lane's own protocol, else the local settings, else the lane's file.
 * The Messages protocol takes BB_CLAUDE_UPSTREAM and the Responses protocol BB_CODEX_UPSTREAM, never the other's: a key
 * must only go to the provider it belongs to, even when an operator has exported the other lane's variable. */
function upstreamFor(protocol, env, cfg, ln) {
    const override = protocol === 'responses' ? env.BB_CODEX_UPSTREAM : env.BB_CLAUDE_UPSTREAM;
    return override || cfg.upstream || ln.upstream;
}

/** One turn. `login` is the lane's, as claude-turn.js has it: { auth, secret: {env} | {file} | {error}, boxEnv, oneModel, meter }. */
async function turn(login) {
    const fail = (what) => { ledger({ type: 'infra', what }); note(`our side failed: ${what}`); return 75; };
    // a write into home/ that what the side left there refused is the side's own failure (hostfile.js homeWriteFailed)
    const own = (e) => homeWriteFailed(e, { ledger, note, fail });
    const hc = harnessCheck();
    if (hc.error) return fail(hc.error);
    const ef = effortFor(E.BB_MODEL, E.BB_EFFORT);
    if (ef.error) return fail(ef.error);
    if (login.secret.error) return fail(login.secret.error);
    const lg = login.secret.env ? { args: ['--token-env', login.secret.env], from: 'env' } : { args: ['--token-file', expand(login.secret.file)], from: 'file' };
    const upstream = upstreamFor(lane.protocol, E, laneCfg, lane);
    if (await meterGate(login, upstream, lg)) return 0; // a plan's window nearly empty: the match is held before any request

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
        '--protocol', lane.protocol || 'anthropic', '--ledger', E.BB_LEDGER, '--limit-usd', E.BB_LIMIT_USD, '--prices', E.BB_PRICES, '--control', control, '--log', plog,
        '--tools', lane.tools.join(','), ...proxyModelArgs(login, E.BB_MODEL)],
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

    // The session: the host's copy is the one that counts. A turn that isn't a resume starts a new one.
    const home = path.join(E.BB_SIDE, 'home');
    fs.mkdirSync(SESSION_DIR, { recursive: true });
    let messages = [], put = null; // put: what was written into the box for this turn
    if (E.BB_RESUME === '1') messages = readMessages();
    else { fs.rmSync(MESSAGES, { force: true }); fs.rmSync(CONTEXT, { force: true }); }
    const lastCtx = messages.length ? readContext() : null;
    try {
        if (messages.length) { put = sessionText(messages); writeHostFile(home, IN_BOX, put); }
        else removeHostFile(home, IN_BOX); // never through a link on the way
    } catch (e) { return own(e); }
    const resumed = messages.length > 0;
    const key = (lane.protocol || 'anthropic') === 'responses' ? cacheKey() : null;
    fs.writeFileSync(path.join(STATE, 'lane-info.json'), JSON.stringify({
        // `version` is the one the harness really is, as claude-turn.js and codex-turn.js write the CLI's: the runner compares it with lane.json
        version: version.VERSION, harness: { name: version.NAME, version: version.VERSION, ...(lane.harness.key ? { key: lane.harness.key } : {}), sha256: hc.sum }, tools: lane.tools, protocol: lane.protocol || 'anthropic',
        effort: { asked: E.BB_EFFORT || null, sent: ef.sent }, upstream: up.upstream || null, login: lg.from, loginSha256: up.tokenSha256 || null, maxTokens: 64000,
        ...(key ? { promptCacheKey: key } : {}),
    }, null, 1) + '\n');

    const boxEnv = [`BB_MODEL=${E.BB_MODEL}`, `BB_BBN_PROTOCOL=${lane.protocol || 'anthropic'}`, `BB_RESUME=${resumed ? 1 : 0}`, `BB_BBN_BASE=http://127.0.0.1:${lane.bridgePort}`, `BB_BRIDGE_PORT=${lane.bridgePort}`,
        ...(ef.sent ? [`BB_EFFORT=${ef.sent}`] : []), ...(key ? [`BB_BBN_CACHE_KEY=${key}`] : []), ...(lastCtx ? [`BB_BBN_CONTEXT=${lastCtx.context}:${lastCtx.chars}`] : []), ...(E.BB_BBN_RETRY_S ? [`BB_BBN_RETRY_S=${E.BB_BBN_RETRY_S}`] : []), ...login.boxEnv].flatMap((kv) => ['--env', kv]);
    const args = ['box', E.BB_SIDE, '--ro-at', sockDir, '/run/proxy', '--ro-at', path.join(LIB, 'box'), '/opt/lane', '--ro-at', path.join(LIB, 'neutral'), '/opt/bbn',
        ...boxEnv, '--', '/bin/bash', '/opt/lane/bbn-inbox.sh'];
    const child = cp.spawn(E.BB_BOX_EXE, args, { stdio: [fs.openSync(E.BB_PROMPT, 'r'), 'pipe', 'inherit'] });
    note(`bbn ${version.VERSION} ${resumed ? `resumed (${messages.length} messages)` : 'started'} (box pid ${child.pid}, ${E.BB_PHASE} ${E.BB_TURN})`);

    // bbn's lines: the tool log and its events go on to lane.out; each message goes to the session file.
    const sessionFd = fs.openSync(MESSAGES, 'a');
    let buf = '', turnEnd = null, crash = null, notes = [];
    const line = (l) => {
        let e; try { e = JSON.parse(l); } catch (err) { return; }
        if (e.type === 'bbn' && e.event === 'message') {
            if (Number.isInteger(e.i) && e.message) { fs.writeSync(sessionFd, JSON.stringify({ i: e.i, message: e.message }) + '\n'); messages[e.i] = e.message; }
            return;
        }
        process.stdout.write(l + '\n');
        if (e.type !== 'bbn') return;
        if (e.event === 'request' && Number.isInteger(e.context) && Number.isInteger(e.chars)) {
            try { fs.writeFileSync(CONTEXT, JSON.stringify({ context: e.context, chars: e.chars }) + '\n'); } catch (err) { /* the next resume has no carried context */ }
        }
        // the trim's line in the ledger (the runner and the sheet count it per phase by its time)
        if (e.event === 'trim') ledger({ type: 'trim', before: e.before, after: e.after, reached: e.reached, results: e.results, chars: e.chars });
        if (e.event === 'turn-end') turnEnd = e;
        if (e.event === 'crash') crash = e.message;
        if (e.event === 'note') notes.push(e.what);
    };
    let exit = null;
    child.stdout.on('data', (d) => {
        buf += d.toString('utf8');
        let i;
        while ((i = buf.indexOf('\n')) >= 0) { const l = buf.slice(0, i); buf = buf.slice(i + 1); line(l); }
    });
    child.on('exit', (code, sig) => { exit = { code: code === null ? 128 : code, sig }; });
    let cut = false;
    process.on('SIGINT', () => {
        if (cut) return;
        cut = true;
        const hit = interrupt(child.pid);
        note(`SIGINT from the runner: SIGINT to bbn ${hit.join(' ') || '(none found)'}`);
        fs.writeFileSync(path.join(control, 'closed'), 'the turn was ended by the benchmark\n');
    });
    for (;;) {
        await sleep(200);
        if (proxyExit !== null && !exit) { interrupt(child.pid); return fail(`the proxy stopped (exit ${proxyExit})`); }
        if (!exit) continue;
        await sleep(100); // the last lines of its output
        if (buf) { line(buf); buf = ''; }
        fs.closeSync(sessionFd);
        note(`bbn exited ${exit.code}${exit.sig ? ` (${exit.sig})` : ''}${turnEnd ? `, ended: ${turnEnd.ended} (${turnEnd.requests} requests, ${turnEnd.messages} messages)` : ', with no end line'}`);
        // The model's copy of the session against what was put there: a difference is flagged, and the file is made again from the host's copy.
        try {
            const now = readHostFile(home, IN_BOX);
            const same = put === null ? true : now !== null && sha(now) === sha(put);
            if (!same) {
                ledger({ type: 'session-tampered', what: now === null ? 'the session file in the box was removed' : 'the session file in the box was changed' });
                note('session-tampered: the model changed or removed its copy of the session file; the host\'s copy is the one that counts');
            }
            writeHostFile(home, IN_BOX, sessionText(messages));
        } catch (e) {
            ledger({ type: 'session-tampered', what: `the session file in the box can't be read or written: ${e.message}` });
            note(`session-tampered: ${e.message}`);
        }
        if (exit.code === 75) return fail(`bbn: ${notes[notes.length - 1] || 'our side failed'}`);
        if (exit.code === 70) return fail(`the harness crashed: ${(crash || '').split('\n')[0]}`);
        return exit.code;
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

module.exports = { run, readMessages, sessionText, effortFor, upstreamFor };
