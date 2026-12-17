'use strict';
// The login of the api-key Claude lane: the user's own API key, as Anthropic's API takes it (x-api-key). The proxy
// (lanes/lib/proxy.js) calls apply() on each forwarded request after it removed every login header the box sent.
module.exports = {
    apply(h, key) { h['x-api-key'] = key; },
};
