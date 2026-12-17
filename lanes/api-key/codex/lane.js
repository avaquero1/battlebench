'use strict';
// The api-key Codex lane: Codex CLI, unmodified, on the user's own OpenAI API key. The key comes from the environment
// (OPENAI_API_KEY, given when the match starts); the runner hands it to this lane alone, this lane to the proxy alone,
// and the CLI in the box gets a placeholder bearer and no key (codex-turn.js). The proxy puts the key on each request.
const path = require('path');
const { run } = require('../../lib/codex-turn');

run({
    auth: path.join(__dirname, 'auth.js'),
    secret: process.env.OPENAI_API_KEY ? { env: 'OPENAI_API_KEY' } : { error: 'no API key: set OPENAI_API_KEY when you start the match' },
});
