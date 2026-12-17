'use strict';
// The login of the api-key Codex lane: the user's own OpenAI API key, as OpenAI's API takes it (Authorization: Bearer).
// The proxy (lanes/lib/proxy.js) calls apply() on each forwarded request after it removed every login header the box sent.
module.exports = {
    apply(h, key) { h.authorization = `Bearer ${key}`; },
};
