'use strict';
// The host's writes inside a folder the model controls (a side's home/ or work/): the same rule as src/hostfile.rs.
// Every part of the path below `base` must be a real folder, and the last part a regular file (or missing). A symbolic
// link, a FIFO, a device, `..` or an absolute `rel` is refused with an Error that names the path, and nothing is written.
const fs = require('fs');
const path = require('path');

const kind = (st) => (st.isSymbolicLink() ? 'a symbolic link' : st.isFIFO() ? 'a FIFO' : st.isSocket() ? 'a socket'
  : st.isBlockDevice() || st.isCharacterDevice() ? 'a device' : st.isDirectory() ? 'a folder' : 'a file');
const refuse = (rel, why) => new Error(`${rel}: ${why} (refused: the host takes only plain files and folders inside the folder)`);

/** Makes the folders of `rel`'s parent below `base` and returns the full path of `rel`. */
function checked(base, rel) {
  if (path.isAbsolute(rel)) throw refuse(rel, 'is an absolute path');
  const parts = rel.split(/[\\/]+/).filter((p) => p && p !== '.');
  if (parts.includes('..')) throw refuse(rel, 'leaves the folder (..)');
  let p = base;
  parts.forEach((n, i) => {
    p = path.join(p, n);
    const last = i === parts.length - 1;
    let st = null;
    try { st = fs.lstatSync(p); } catch (e) { if (e.code !== 'ENOENT') throw refuse(rel, e.message); }
    if (!st && !last) { fs.mkdirSync(p); st = fs.lstatSync(p); }
    if (!st) return;
    if (last ? !st.isFile() : !st.isDirectory()) throw refuse(rel, last ? `is ${kind(st)}` : `has ${kind(st)} on the way, not a folder`);
  });
  return p;
}

/** Writes `data` to the regular file `base/rel` (made when missing, with the folders on the way). */
function writeHostFile(base, rel, data) {
  const p = checked(base, rel);
  const fd = fs.openSync(p, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_TRUNC | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK, 0o644);
  try { fs.writeFileSync(fd, data); } finally { fs.closeSync(fd); }
}

module.exports = { writeHostFile };
