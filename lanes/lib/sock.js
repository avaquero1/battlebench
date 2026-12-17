'use strict';
// Where a lane's unix socket goes. A socket's path must fit in sun_path: 108 bytes with its closing NUL, so 107. A
// match folder deep in the file system can pass that, and then listen() fails (EINVAL). Such a socket goes in a new
// short folder under the system's temp folder (TMPDIR, else /tmp), made for the turn and removed after it. The box
// sees the socket's folder at a fixed short path, so the folder can be anywhere on the host.
//
//   node lanes/lib/sock.js NAME DIR...   prints, for each DIR, the bytes and the path NAME would have (a short folder
//                                        shows as bb-sock-XXXXXX), longest first; exits 1 if one doesn't fit
const fs = require('fs');
const os = require('os');
const path = require('path');

const MAX = 107;
const bytes = (p) => Buffer.byteLength(p);

/** Where socket `name` for folder `dir` would go: { path, bytes, moved, fits } (a moved one with bb-sock-XXXXXX). */
function plan(dir, name) {
    const own = path.join(dir, name);
    if (bytes(own) <= MAX) return { path: own, bytes: bytes(own), moved: false, fits: true };
    const p = path.join(os.tmpdir(), 'bb-sock-XXXXXX', name);
    return { path: p, bytes: bytes(p), moved: true, fits: bytes(p) <= MAX, own, ownBytes: bytes(own) };
}

/** Why a socket path can't be used, in words. */
const tooLong = (p) => `the socket path ${p} is ${bytes(p)} bytes, and a unix socket path must fit in ${MAX}`;

/**
 * Makes the folder for socket `name` of `dir`: `dir` itself when the path fits, else a new short folder (mode 700).
 * Returns { path, dir, moved, remove() }. Throws, with a clear message, when no folder fits.
 */
function make(dir, name) {
    const pl = plan(dir, name);
    if (!pl.fits) throw new Error(`${tooLong(pl.own)}; the temp folder ${os.tmpdir()} is too long for the short folder (set TMPDIR to a shorter one)`);
    if (!pl.moved) {
        fs.mkdirSync(dir, { recursive: true });
        return { path: pl.path, dir, moved: false, remove: () => fs.rmSync(pl.path, { force: true }) };
    }
    const d = fs.mkdtempSync(path.join(os.tmpdir(), 'bb-sock-'));
    return { path: path.join(d, name), dir: d, moved: true, remove: () => fs.rmSync(d, { recursive: true, force: true }) };
}

if (require.main === module) {
    const [name, ...dirs] = process.argv.slice(2);
    if (!name || !dirs.length) { console.error('usage: node sock.js NAME DIR...'); process.exit(2); }
    const all = dirs.map((d) => plan(path.resolve(d), name)).sort((a, b) => b.bytes - a.bytes);
    for (const p of all) console.log(`${p.bytes} ${p.path}${p.moved ? ` (a short folder: ${p.own} is ${p.ownBytes} bytes)` : ''}${p.fits ? '' : ' TOO LONG'}`);
    process.exit(all.every((p) => p.fits) ? 0 : 1);
}

module.exports = { MAX, plan, make, tooLong };
