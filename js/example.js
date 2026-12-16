// The example of design 2.4: drive somewhere, aim at the enemy when it is in sight, fire.
let home;
function setup(game) {
  home = game.me;
  console.log("side", game.side, "seed", game.seed, "walls", game.walls.length);
}
function tick(view) {
  const e = view.enemy;                       // null when the enemy is out of sight
  if (!e) return { drive: 0.5, body: Math.random() < 0.02 ? Math.random() * 360 : undefined };
  const aim = Math.atan2(e.y - view.me.y, e.x - view.me.x) * 180 / Math.PI;
  return { drive: 0, turret: aim, fire: true };
}
