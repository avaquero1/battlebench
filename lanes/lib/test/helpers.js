'use strict';
// Helpers for the lanes' tests: a FAKE Anthropic upstream (fake-anthropic.js), a proxy in front of it, requests the way
// the box's CLI makes them, and a search of every file for the test secret. No model is called, no network is used,
// and the secret is a random test token. Copied from Screeps Bench's lane tests.
const test = require('node:test');
const cp = require('child_process');
const crypto = require('crypto');
const fs = require('fs');
const http = require('http');
const os = require('os');
const path = require('path');
const prices = require('../prices');

const ROOT = path.resolve(__dirname, '..', '..', '..');
const NODE = process.execPath;
const TMP = path.join(process.env.BB_TEST_TMP || path.join(ROOT, 'target', 'test-lanes'), path.basename(require.main ? require.main.filename : 'x', '.test.js'));
fs.rmSync(TMP, { recursive: true, force: true });
fs.mkdirSync(TMP, { recursive: true });
const P = prices.load(path.join(ROOT, 'prices', '2026-12-13.json'));
const HAIKU = prices.row(P, 'claude-haiku-5-5');

// A random test login: it must reach the upstream and never show up in any file the proxy writes.
const TOKEN = `bb1test-${crypto.randomBytes(24).toString('hex')}`;
const TOKEN_FILE = path.join(TMP, 'secrets', 'token');
fs.mkdirSync(path.dirname(TOKEN_FILE), { recursive: true, mode: 0o700 });
fs.writeFileSync(TOKEN_FILE, `${TOKEN}\n`, { mode: 0o600 });
const TOKEN_SHA = crypto.createHash('sha256').update(TOKEN).digest('hex');

const CHILDREN = [];
let SOCKS = null;
test.after(() => {
    for (const c of CHILDREN) try { c.kill('SIGTERM'); } catch (e) { /* gone */ }
    if (SOCKS) fs.rmSync(SOCKS, { recursive: true, force: true });
});

// A unix socket's path must fit in 108 bytes. In a checkout deep in the file system the folders under TMP are longer
// than that, and listen() fails, so such a socket goes in a short folder of its own under the system's temp folder.
function sockPath(dir, name) {
    const p = path.join(dir, name);
    if (Buffer.byteLength(p) <= 100) return p;
    if (!SOCKS) {
        const base = Buffer.byteLength(os.tmpdir()) <= 60 ? os.tmpdir() : '/tmp';
        SOCKS = fs.mkdtempSync(path.join(base, 'bb-sock-'));
    }
    const d = path.join(SOCKS, crypto.createHash('sha256').update(dir).digest('hex').slice(0, 12));
    fs.mkdirSync(d, { recursive: true });
    return path.join(d, name);
}

function startFake(name, script, fakeFile = 'fake-anthropic.js') {
    const dir = path.join(TMP, name);
    fs.mkdirSync(dir, { recursive: true });
    const sc = Object.assign({ log: path.join(dir, 'fake.log'), tokenSha256: TOKEN_SHA, model: 'claude-haiku-5-5', meterFile: path.join(dir, 'meter.json') }, script);
    fs.writeFileSync(path.join(dir, 'script.json'), JSON.stringify(sc));
    const sock = sockPath(dir, 'fake.sock');
    const child = cp.spawn(NODE, [path.join(__dirname, fakeFile), path.join(dir, 'script.json'), sock], { stdio: ['ignore', 'pipe', 'inherit'] });
    CHILDREN.push(child);
    return new Promise((resolve, reject) => {
        child.on('exit', (code) => reject(new Error(`the fake upstream exited (${code}) before it was ready`)));
        child.stdout.once('data', () => resolve({ dir, sock, child, log: () => readJsonl(sc.log), stop: () => child.kill('SIGTERM') }));
    });
}
const readJsonl = (f) => { try { return fs.readFileSync(f, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)); } catch (e) { return []; } };

function startProxy(name, fake, extra = {}) {
    const dir = path.join(TMP, name, 'proxy');
    fs.mkdirSync(path.join(dir, 'control'), { recursive: true });
    const ledger = path.join(dir, 'ledger.jsonl');
    fs.writeFileSync(ledger, extra.ledger || '');
    const sock = extra.listen || sockPath(dir, 'proxy.sock');
    const login = extra.tokenEnv ? ['--token-env', 'BB_CLAUDE_OAUTH_TOKEN'] : ['--token-file', extra.tokenFile || TOKEN_FILE];
    const env = Object.assign({}, process.env, extra.tokenEnv ? { BB_CLAUDE_OAUTH_TOKEN: extra.tokenEnv } : {});
    const auth = extra.auth || path.join(ROOT, 'lanes', 'api-key', 'claude', 'auth.js');
    const child = cp.spawn(NODE, [path.join(__dirname, '..', 'proxy.js'), '--listen', sock, '--upstream', `unix:${fake.sock}`, '--auth', auth, ...login,
        '--ledger', ledger, '--limit-usd', String(extra.usd || 1), '--prices', path.join(ROOT, 'prices', extra.prices || '2026-12-13.json'), '--control', path.join(dir, 'control'),
        '--log', path.join(dir, 'proxy.log'), '--tools', extra.tools || 'Bash,Read,Write,Edit,Glob,Grep', ...(extra.model ? ['--model', extra.model] : []), ...(extra.protocol ? ['--protocol', extra.protocol] : []), ...(extra.args || [])], { stdio: ['ignore', 'pipe', 'pipe'], env });
    CHILDREN.push(child);
    let err = '';
    child.stderr.on('data', (d) => { err += d; });
    return new Promise((resolve) => {
        child.on('exit', (code) => resolve({ exitCode: code, err }));
        child.stdout.once('data', () => resolve({ dir, sock, child, ledger: () => readJsonl(ledger), stop: () => child.kill('SIGTERM') }));
    });
}

/** A request to the proxy's socket the way the box's claude makes one (with the placeholder login). */
function call(sock, body, { pathName = '/v1/messages?beta=true', headers = {} } = {}) {
    return new Promise((resolve, reject) => {
        const data = Buffer.from(JSON.stringify(body));
        const req = http.request({ socketPath: sock, method: 'POST', path: pathName, headers: Object.assign({ 'content-type': 'application/json', 'content-length': data.length, 'x-api-key': 'bb1-placeholder-not-a-key', 'anthropic-version': '2023-06-01' }, headers) }, (res) => {
            let b = ''; res.on('data', (d) => { b += d; }); res.on('end', () => resolve({ status: res.statusCode, body: b }));
        });
        req.on('error', reject);
        req.end(data);
    });
}
const tool = (name) => ({ name, description: 'x', input_schema: { type: 'object' } });
const msg = (extra = {}) => Object.assign({ model: 'claude-haiku-5-5', max_tokens: 100, stream: true, messages: [{ role: 'user', content: 'hi' }], tools: [tool('Bash')] }, extra);

/** Every file under a folder, as text, searched for the token (and its base64), by content. Returns the hits. */
function tokenHits(dir) {
    const hits = [];
    const needles = [TOKEN, Buffer.from(TOKEN).toString('base64')];
    const walk = (d) => {
        for (const e of fs.readdirSync(d, { withFileTypes: true })) {
            const p = path.join(d, e.name);
            if (e.isDirectory()) walk(p);
            else if (e.isFile() && p !== TOKEN_FILE) { const s = fs.readFileSync(p, 'latin1'); if (needles.some((n) => s.includes(n))) hits.push(p); }
        }
    };
    walk(dir);
    return hits;
}

module.exports = { ROOT, NODE, TMP, P, HAIKU, TOKEN, TOKEN_FILE, TOKEN_SHA, startFake, startProxy, readJsonl, call, tool, msg, tokenHits };
