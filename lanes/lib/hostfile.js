'use strict';
// The host's writes inside a folder the model controls (a side's home/ or work/): the same rule as src/hostfile.rs.
// Every part of the path below `base` must be a real folder, and the last part a regular file (or missing). A symbolic
// link, a FIFO, a device, `..` or an absolute `rel` is refused with an Error that names the path, and nothing is written.
// As in the Rust helper, the file is opened without emptying it, the open file is checked to be `rel` under `base`'s
// real path (/proc/self/fd), and only then emptied and written: a folder on the way that turned into a link between the
// check and the open leaves the file it points at as it was.
// As in the Rust helper, an error the side's folder can cause (a link, a FIFO, a folder where the file goes, a file or
// folder it made read-only: the errno list in `ioErr`) carries REFUSED, and `isRefusal` finds it: the side's failure. Any
// other error (the host's disk is full, an I/O error) says "(the host's error)": our side failed.
const fs = require('fs');
const path = require('path');

const kind = (st) => (st.isSymbolicLink() ? 'a symbolic link' : st.isFIFO() ? 'a FIFO' : st.isSocket() ? 'a socket'
  : st.isBlockDevice() || st.isCharacterDevice() ? 'a device' : st.isDirectory() ? 'a folder' : 'a file');
const REFUSED = '(refused: the host takes only plain files and folders inside the folder)';
const refuse = (rel, why) => new Error(`${rel}: ${why} ${REFUSED}`);
// EPERM ENOENT ENXIO EACCES EEXIST ENOTDIR EISDIR ETXTBSY EROFS ENOTEMPTY ELOOP: src/hostfile.rs's list
const SIDES = new Set(['EPERM', 'ENOENT', 'ENXIO', 'EACCES', 'EEXIST', 'ENOTDIR', 'EISDIR', 'ETXTBSY', 'EROFS', 'ENOTEMPTY', 'ELOOP']);
/** An error from the system on `rel`: a refusal when what the side left there can cause it, else the host's own error. */
const ioErr = (rel, e) => (SIDES.has(e.code) ? refuse(rel, e.message) : new Error(`${rel}: ${e.message} (the host's error)`));
/** True when `e` (from this module) is a refusal: the side's doing, not the host's. */
const isRefusal = (e) => !!e && String(e.message || e).includes(REFUSED);

/** Test-only: `beforeOpen(fullPath)` runs between the check and the open (a folder swapped for a link there). */
const hooks = { beforeOpen: null };

/** Makes the folders of `rel`'s parent below `base`; returns the full path of `rel`, its parts, and whether it exists. */
function checked(base, rel) {
  if (path.isAbsolute(rel)) throw refuse(rel, 'is an absolute path');
  const parts = rel.split(/[\\/]+/).filter((p) => p && p !== '.');
  if (parts.includes('..')) throw refuse(rel, 'leaves the folder (..)');
  let p = base, exists = false;
  parts.forEach((n, i) => {
    p = path.join(p, n);
    const last = i === parts.length - 1;
    let st = null;
    try { st = fs.lstatSync(p); } catch (e) { if (e.code !== 'ENOENT') throw ioErr(rel, e); }
    if (!st && !last) { try { fs.mkdirSync(p); st = fs.lstatSync(p); } catch (e) { throw ioErr(rel, e); } }
    if (!st) return;
    if (last ? !st.isFile() : !st.isDirectory()) throw refuse(rel, last ? `is ${kind(st)}` : `has ${kind(st)} on the way, not a folder`);
    if (last) exists = true;
  });
  return { p, parts, exists };
}

/** Writes `data` to the regular file `base/rel` (made when missing, with the folders on the way). */
function writeHostFile(base, rel, data) {
  const { p, parts, exists } = checked(base, rel);
  if (hooks.beforeOpen) hooks.beforeOpen(p);
  const c = fs.constants;
  // a file that wasn't there is made new (O_EXCL): a swapped folder can't make this open reach a file that exists
  let fd;
  try { fd = fs.openSync(p, c.O_WRONLY | c.O_CREAT | (exists ? 0 : c.O_EXCL) | c.O_NOFOLLOW | c.O_NONBLOCK, 0o644); } catch (e) { throw ioErr(rel, e); }
  try {
    if (!fs.fstatSync(fd).isFile()) throw refuse(rel, 'changed while it was opened');
    let real;
    try { real = fs.readlinkSync(`/proc/self/fd/${fd}`); } catch (e) { throw new Error(`${rel}: ${e.message} (the host's error)`); }
    if (real !== path.join(fs.realpathSync(base), ...parts)) throw refuse(rel, 'changed while it was opened');
    try { fs.ftruncateSync(fd, 0); fs.writeFileSync(fd, data); } catch (e) { throw ioErr(rel, e); }
  } finally { fs.closeSync(fd); }
}

/**
 * Reads the regular file `base/rel` and returns its bytes, or null when it isn't there. The same rule as the write: a
 * link, a FIFO or a device on the way or at the end is refused with an Error and nothing is read through it.
 */
function readHostFile(base, rel) {
  if (path.isAbsolute(rel)) throw refuse(rel, 'is an absolute path');
  const parts = rel.split(/[\\/]+/).filter((p) => p && p !== '.');
  if (parts.includes('..')) throw refuse(rel, 'leaves the folder (..)');
  let p = base;
  for (let i = 0; i < parts.length; i++) {
    p = path.join(p, parts[i]);
    const last = i === parts.length - 1;
    let st;
    try { st = fs.lstatSync(p); } catch (e) { if (e.code === 'ENOENT') return null; throw ioErr(rel, e); }
    if (last ? !st.isFile() : !st.isDirectory()) throw refuse(rel, last ? `is ${kind(st)}` : `has ${kind(st)} on the way, not a folder`);
  }
  const c = fs.constants;
  let fd;
  try { fd = fs.openSync(p, c.O_RDONLY | c.O_NOFOLLOW | c.O_NONBLOCK); } catch (e) { throw ioErr(rel, e); }
  try {
    if (!fs.fstatSync(fd).isFile()) throw refuse(rel, 'changed while it was opened');
    let real;
    try { real = fs.readlinkSync(`/proc/self/fd/${fd}`); } catch (e) { throw new Error(`${rel}: ${e.message} (the host's error)`); }
    if (real !== path.join(fs.realpathSync(base), ...parts)) throw refuse(rel, 'changed while it was opened');
    return fs.readFileSync(fd);
  } finally { fs.closeSync(fd); }
}

/**
 * Removes `base/rel` when it is there (a file, a link or a FIFO itself, never what a link points at, never a folder).
 * Every part on the way must be a real folder, as for a write: a link on the way is refused and nothing is removed.
 */
function removeHostFile(base, rel) {
  if (path.isAbsolute(rel)) throw refuse(rel, 'is an absolute path');
  const parts = rel.split(/[\\/]+/).filter((p) => p && p !== '.');
  if (parts.includes('..')) throw refuse(rel, 'leaves the folder (..)');
  let p = base;
  for (let i = 0; i < parts.length; i++) {
    p = path.join(p, parts[i]);
    const last = i === parts.length - 1;
    let st;
    try { st = fs.lstatSync(p); } catch (e) { if (e.code === 'ENOENT') return; throw ioErr(rel, e); }
    if (last ? st.isDirectory() : !st.isDirectory()) throw refuse(rel, last ? 'is a folder' : `has ${kind(st)} on the way, not a folder`);
  }
  try { fs.unlinkSync(p); } catch (e) { if (e.code !== 'ENOENT') throw ioErr(rel, e); }
}

/**
 * What a lane does when its write of the CLI's settings or session into the side's home/ failed with `e`. Refused by what
 * the side left there (a link, a FIFO, a file it made read-only): the side's own failure (review #2), not ours, and every
 * later launch would meet it too. The lane writes a `host-refused` line and ends the turn with exit 1; the runner fails
 * the side and the match goes on. Any other error (a full disk) is ours: `fail` writes `infra` and returns 75, a void.
 */
function homeWriteFailed(e, { ledger, note, fail }) {
  if (!isRefusal(e)) return fail(`home/${e.message}`);
  ledger({ type: 'host-refused', what: `home/${e.message}` });
  note(`the side's own failure: home/${e.message}`);
  return 1;
}

module.exports = { writeHostFile, readHostFile, removeHostFile, isRefusal, ioErr, homeWriteFailed, hooks };
