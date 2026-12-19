'use strict';
// The rule for a file that holds a login (a token file, an API key file, a login that is a file of more than one line): a regular file
// (not a link), owned by this user, mode 600 or stricter. Shared by the proxy (lanes/lib/proxy.js) and the lanes' auth
// modules, so the rule is written once. Nothing here prints or returns what is in the file.
const fs = require('fs');

/** Throws an Error (that names the file, never its content) unless `file` is a safe login file. Returns its stat. */
function check(file) {
    const st = fs.lstatSync(file);
    if (!st.isFile()) throw new Error(`${file} is not a regular file`);
    if (st.uid !== process.getuid()) throw new Error(`${file} is not owned by this user`);
    if (st.mode & 0o077) throw new Error(`${file} is readable by others (mode ${(st.mode & 0o777).toString(8)}): chmod 600 it`);
    return st;
}

module.exports = { check };
