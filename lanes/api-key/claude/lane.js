'use strict';
// The api-key Claude lane: Claude Code, unmodified, on the user's own Anthropic API key. The key comes from the
// environment (ANTHROPIC_API_KEY, given when the match starts); the runner hands it to this lane alone, this lane to the
// proxy alone, and the CLI in the box sees only a placeholder. The proxy puts the key on each request (auth.js).
const path = require('path');
const { run } = require('../../lib/claude-turn');

run({
    auth: path.join(__dirname, 'auth.js'),
    secret: process.env.ANTHROPIC_API_KEY ? { env: 'ANTHROPIC_API_KEY' } : { error: 'no API key: set ANTHROPIC_API_KEY when you start the match' },
    // The CLI sends this as x-api-key; the proxy drops it and sends the real key from outside the box.
    boxEnv: ['ANTHROPIC_API_KEY=bb1-placeholder-not-a-key'],
    // One model per side: the CLI's background requests (a small model, subagents) use the side's model too, and the proxy
    // refuses a request for any other, which the ledger shows as `off-model` (claude-turn.js).
    oneModel: true,
});
