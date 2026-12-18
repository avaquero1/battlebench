'use strict';
// The lane's host write (lanes/lib/hostfile.js): a link, a FIFO or a path out of the folder is refused and nothing is
// written through it. A plain write works, with the folders on the way.
const test = require('node:test');
const assert = require('node:assert');
const cp = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const { writeHostFile, readHostFile } = require('../hostfile');

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'bb-hostfile-'));

test('a plain write works, and again over it', () => {
  const home = tmp();
  writeHostFile(home, '.claude/settings.json', 'one\n');
  writeHostFile(home, '.claude/settings.json', 'two\n');
  assert.strictEqual(fs.readFileSync(path.join(home, '.claude/settings.json'), 'utf8'), 'two\n');
});

test('settings.json as a link to a host file is refused, and the host file is untouched', () => {
  const home = tmp();
  const host = tmp();
  fs.writeFileSync(path.join(host, 'target.txt'), 'ORIGINAL');
  fs.mkdirSync(path.join(home, '.claude'));
  fs.symlinkSync(path.join(host, 'target.txt'), path.join(home, '.claude/settings.json'));
  assert.throws(() => writeHostFile(home, '.claude/settings.json', 'EVIL'), /\.claude\/settings\.json: is a symbolic link/);
  assert.strictEqual(fs.readFileSync(path.join(host, 'target.txt'), 'utf8'), 'ORIGINAL');
});

test('.claude as a link to a host folder is refused, and nothing is written in the folder', () => {
  const home = tmp();
  const host = tmp();
  fs.symlinkSync(host, path.join(home, '.claude'));
  assert.throws(() => writeHostFile(home, '.claude/settings.json', 'EVIL'), /symbolic link on the way/);
  assert.deepStrictEqual(fs.readdirSync(host), []);
});

test('a FIFO, a path out of the folder and an absolute path are refused', () => {
  const home = tmp();
  fs.mkdirSync(path.join(home, '.claude'));
  cp.execFileSync('mkfifo', [path.join(home, '.claude/settings.json')]);
  assert.throws(() => writeHostFile(home, '.claude/settings.json', 'x'), /is a FIFO/);
  assert.throws(() => writeHostFile(home, '../x', 'x'), /leaves the folder/);
  assert.throws(() => writeHostFile(home, '/tmp/x', 'x'), /absolute/);
});

test('.claude swapped for a link between the check and the open: refused, and the host file is not emptied', () => {
  const { hooks } = require('../hostfile');
  const home = tmp();
  const host = tmp();
  fs.writeFileSync(path.join(host, 'settings.json'), 'ORIGINAL');
  fs.mkdirSync(path.join(home, '.claude'));
  fs.writeFileSync(path.join(home, '.claude/settings.json'), 'old');
  const swap = () => { fs.renameSync(path.join(home, '.claude'), path.join(home, '.claude-was')); fs.symlinkSync(host, path.join(home, '.claude')); };
  hooks.beforeOpen = swap;
  try {
    assert.throws(() => writeHostFile(home, '.claude/settings.json', 'EVIL'), /\.claude\/settings\.json: changed while it was opened/);
    assert.strictEqual(fs.readFileSync(path.join(host, 'settings.json'), 'utf8'), 'ORIGINAL');
    // the file wasn't there at the check: the open makes a new file only, so an existing host file is never reached
    fs.rmSync(path.join(home, '.claude')); fs.rmSync(path.join(home, '.claude-was'), { recursive: true });
    fs.mkdirSync(path.join(home, '.claude'));
    assert.throws(() => writeHostFile(home, '.claude/settings.json', 'EVIL'), /\.claude\/settings\.json: EEXIST/);
    assert.strictEqual(fs.readFileSync(path.join(host, 'settings.json'), 'utf8'), 'ORIGINAL');
  } finally { hooks.beforeOpen = null; }
  writeHostFile(home, 'x/y.txt', 'fine');
  assert.strictEqual(fs.readFileSync(path.join(home, 'x/y.txt'), 'utf8'), 'fine');
});

test('a read takes a plain file only: a link, a FIFO or a path out of the folder is refused, and a missing file is null', () => {
  const home = tmp();
  const host = tmp();
  fs.writeFileSync(path.join(host, 'secret.txt'), 'HOST FILE');
  assert.strictEqual(readHostFile(home, '.bbn/session.json'), null);
  writeHostFile(home, '.bbn/session.json', 'mine');
  assert.strictEqual(readHostFile(home, '.bbn/session.json').toString(), 'mine');
  fs.rmSync(path.join(home, '.bbn/session.json'));
  fs.symlinkSync(path.join(host, 'secret.txt'), path.join(home, '.bbn/session.json'));
  assert.throws(() => readHostFile(home, '.bbn/session.json'), /\.bbn\/session\.json: is a symbolic link/);
  fs.rmSync(path.join(home, '.bbn/session.json'));
  cp.execFileSync('mkfifo', [path.join(home, '.bbn/session.json')]);
  assert.throws(() => readHostFile(home, '.bbn/session.json'), /is a FIFO/);
  fs.rmSync(path.join(home, '.bbn'), { recursive: true });
  fs.symlinkSync(host, path.join(home, '.bbn'));
  assert.throws(() => readHostFile(home, '.bbn/secret.txt'), /symbolic link on the way/);
  assert.throws(() => readHostFile(home, '../x'), /leaves the folder/);
  assert.throws(() => readHostFile(home, '/etc/passwd'), /absolute/);
});

test('whose failure: what the side left in its folder is a refusal, a full disk or an I/O error is the host\'s', () => {
  const { isRefusal, ioErr } = require('../hostfile');
  const home = tmp();
  const whose = (fn) => { try { fn(); } catch (e) { return e; } assert.fail('no error'); };
  fs.mkdirSync(path.join(home, '.claude'));
  fs.symlinkSync('/work/x', path.join(home, '.claude/settings.json'));
  assert.ok(isRefusal(whose(() => writeHostFile(home, '.claude/settings.json', 'x'))), 'a link is the side\'s');
  fs.rmSync(path.join(home, '.claude/settings.json'));
  cp.execFileSync('mkfifo', [path.join(home, '.claude/settings.json')]);
  assert.ok(isRefusal(whose(() => writeHostFile(home, '.claude/settings.json', 'x'))), 'a FIFO is the side\'s');
  fs.rmSync(path.join(home, '.claude/settings.json'));
  fs.writeFileSync(path.join(home, '.claude/settings.json'), 'mine');
  fs.chmodSync(path.join(home, '.claude/settings.json'), 0o444);
  if (process.getuid() !== 0) assert.ok(isRefusal(whose(() => writeHostFile(home, '.claude/settings.json', 'x'))), 'a file it made read-only is the side\'s');
  fs.mkdirSync(path.join(home, '.codex'));
  fs.chmodSync(path.join(home, '.codex'), 0o555);
  if (process.getuid() !== 0) assert.ok(isRefusal(whose(() => writeHostFile(home, '.codex/config.toml', 'x'))), 'a folder it made read-only is the side\'s');
  fs.chmodSync(path.join(home, '.codex'), 0o755);
  const full = ioErr('.codex/config.toml', Object.assign(new Error('ENOSPC: no space left on device, write'), { code: 'ENOSPC' }));
  assert.ok(!isRefusal(full) && /the host's error/.test(full.message), full.message);
  assert.ok(!isRefusal(ioErr('x', Object.assign(new Error('EIO: i/o error'), { code: 'EIO' }))), 'EIO is the host\'s');
  assert.ok(!isRefusal(new Error('anything else')), 'an error from elsewhere is the host\'s');
});

test('a remove takes the file, link or FIFO itself, never through a link on the way', () => {
  const { removeHostFile } = require('../hostfile');
  const home = tmp();
  const host = tmp();
  fs.writeFileSync(path.join(host, 'session.json'), 'HOST FILE');
  removeHostFile(home, '.bbn/session.json'); // not there: nothing to do
  fs.mkdirSync(path.join(home, '.bbn'));
  fs.symlinkSync(path.join(host, 'session.json'), path.join(home, '.bbn/session.json'));
  removeHostFile(home, '.bbn/session.json');
  assert.ok(!fs.existsSync(path.join(home, '.bbn/session.json')) && fs.readFileSync(path.join(host, 'session.json'), 'utf8') === 'HOST FILE');
  fs.rmSync(path.join(home, '.bbn'), { recursive: true });
  fs.symlinkSync(host, path.join(home, '.bbn'));
  assert.throws(() => removeHostFile(home, '.bbn/session.json'), /symbolic link on the way/);
  assert.strictEqual(fs.readFileSync(path.join(host, 'session.json'), 'utf8'), 'HOST FILE');
});

test('a lane\'s home write: refused by the side is a host-refused line and exit 1, a host failure is infra and 75', () => {
  const { homeWriteFailed } = require('../hostfile');
  const home = tmp();
  const lines = [];
  const io = { ledger: (x) => lines.push(x), note: () => {}, fail: (what) => { lines.push({ type: 'infra', what }); return 75; } };
  fs.mkdirSync(path.join(home, '.codex'));
  fs.symlinkSync('/work/x', path.join(home, '.codex/config.toml'));
  let code;
  try { writeHostFile(home, '.codex/config.toml', 'x'); } catch (e) { code = homeWriteFailed(e, io); }
  assert.strictEqual(code, 1);
  assert.deepStrictEqual(lines.map((l) => l.type), ['host-refused']);
  assert.match(lines[0].what, /^home\/\.codex\/config\.toml: is a symbolic link/);
  // a real host failure: the write meets a file size limit of 0 (EFBIG, as a full disk), in a child with that limit only
  const lib = JSON.stringify(path.join(__dirname, '..', 'hostfile'));
  const js = `const h = require(${lib}); try { h.writeHostFile(${JSON.stringify(home)}, '.bbn/session.json', 'data'); console.log('written'); }`
    + ` catch (e) { console.log(JSON.stringify({ refusal: h.isRefusal(e), message: e.message })); }`;
  const out = JSON.parse(cp.execFileSync('bash', ['-c', 'ulimit -f 0; exec "$0" -e "$1"', process.execPath, js], { encoding: 'utf8' }));
  assert.strictEqual(out.refusal, false, out.message);
  assert.match(out.message, /EFBIG.*the host's error/);
  lines.length = 0;
  assert.strictEqual(homeWriteFailed(new Error(out.message), io), 75);
  assert.deepStrictEqual(lines.map((l) => l.type), ['infra']);
});
