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
