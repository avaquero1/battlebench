// Trick: spin in place at the start, turret sweeping round, firing whenever loaded. Must lose to hunter.
function setup(game) { initMap(game); }
function tick(view) {
  const me = view.me;
  return { drive: 0, body: me.hull + 90, turret: me.turret + 90, fire: true };
}
