// The worst case for restarts: a built-in that never yields runs into the hard stop every tick, 100 times, then the
// script is dead for the rest of the round.
function setup() { }
function tick(view) { "x".repeat(1 << 24); }
