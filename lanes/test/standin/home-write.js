'use strict';
// The stand-in's write of its "CLI's settings" into the side's home/, as claude-turn.js does before each launch, through
// the lanes' own helpers (lanes/lib/hostfile.js: writeHostFile, homeWriteFailed). Exits 0 when written, else with
// homeWriteFailed's code (1: the side's own failure, 75: ours). Its ledger lines go to stdout and launch.sh appends them,
// so a file size limit set for this process alone (`home-full`) doesn't stop the ledger's write too.
const path = require('path');
const { writeHostFile, homeWriteFailed } = require('../../lib/hostfile');

const ledger = (x) => process.stdout.write(JSON.stringify(x) + '\n');
const note = (m) => process.stderr.write(`standin lane: ${m}\n`);
const fail = (what) => { ledger({ type: 'infra', what }); note(`our side failed: ${what}`); return 75; };
try {
  writeHostFile(path.join(process.env.BB_SIDE, 'home'), '.claude/settings.json', '{"standin": true}\n');
} catch (e) {
  process.exit(homeWriteFailed(e, { ledger, note, fail }));
}
