'use strict';
// The harness's name, version and hash (the neutral harness design, 7.1 and 8). The hash covers every file of this folder: the
// loop, the adapters, the tools and the fixed texts. `lane.json` of a neutral lane pins it (`harness.sha256`), and the lane
// refuses a harness that differs. After a change that a model can't notice (design 8) update the pin; after any other
// change bump VERSION too (a new cell).
//   node lanes/lib/neutral/version.js            prints the hash
//   node lanes/lib/neutral/version.js --pin F... writes it into each lane.json F (harness.sha256): every neutral lane pins the same one
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const NAME = 'bbn';
const VERSION = '1';

/** sha256 over the folder's .js files: for each, in name order, its name and its bytes. */
function sha256(dir = __dirname) {
    const h = crypto.createHash('sha256');
    for (const f of fs.readdirSync(dir).filter((x) => x.endsWith('.js')).sort()) {
        h.update(`${f}\0${fs.statSync(path.join(dir, f)).size}\0`).update(fs.readFileSync(path.join(dir, f))).update('\0');
    }
    return h.digest('hex');
}

if (require.main === module) {
    const i = process.argv.indexOf('--pin');
    if (i < 0) console.log(sha256());
    else {
        const files = process.argv.slice(i + 1);
        if (!files.length) throw new Error('--pin needs the lane.json files to pin');
        const sum = sha256();
        for (const f of files) {
            // only the hash changes in the file: its layout stays as written
            const text = fs.readFileSync(f, 'utf8');
            const re = /("harness"\s*:\s*\{[^}]*"sha256"\s*:\s*")[0-9a-f]*(")/;
            if (!re.test(text)) throw new Error(`${f} has no harness.sha256 to pin`);
            fs.writeFileSync(f, text.replace(re, `$1${sum}$2`));
            console.log(`${f}: harness ${NAME} ${VERSION} ${sum}`);
        }
    }
}

module.exports = { NAME, VERSION, sha256 };
