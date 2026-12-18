'use strict';
// The api-key neutral Claude lane: Claude models through the Battle Bench neutral harness (lib/neutral), on the user's own
// Anthropic API key. The key comes from the environment (ANTHROPIC_API_KEY, given when the match starts); the runner hands it
// to this lane alone, this lane to the proxy alone, and the box sees only a placeholder. The proxy puts the key on each
// request (the auth module of api-key/claude is the same).
const path = require('path');
const { run } = require('../../lib/neutral-turn');

run({
    auth: path.join(__dirname, '..', 'claude', 'auth.js'),
    secret: process.env.ANTHROPIC_API_KEY ? { env: 'ANTHROPIC_API_KEY' } : { error: 'no API key: set ANTHROPIC_API_KEY when you start the match' },
    boxEnv: [],
    // One model per side: the proxy refuses a request for any other (`off-model` in the ledger).
    oneModel: true,
});
