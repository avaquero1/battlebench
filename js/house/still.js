// still: sits at its start. Turns its turret toward the enemy when it sees it and fires at once, without leading.
// The rating's zero.
function setup(game) { initMap(game); }
function tick(view) {
  const e = view.enemy;
  if (!e) return {};
  return { turret: ang(e.x - view.me.x, e.y - view.me.y), fire: true };
}
