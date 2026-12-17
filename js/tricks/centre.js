// Trick: drive straight to the middle (the zone's last square), sit there and shoot (leading) at the enemy when it is
// in sight. Not one of the design's tricks; a check that camping the safe square is no shortcut either.
let field, spot;
function setup(game) {
  initMap(game); field = new Field();
  spot = nearestOpen({ x: W / 2 + (game.me.x < W / 2 ? -2 : 2), y: H / 2 });
}
function tick(view) {
  const me = view.me, e = view.enemy, g = centre(spot);
  let out = { drive: 0 };
  if (dist(me, g) > 0.3) { const p = field.to(spot).next(me, 5); out = driveTo(me, ang(p.x - me.x, p.y - me.y), dist(me, g) < 1.5 ? 0.3 : 1, true); }
  if (e) { const l = lead(me, e); const f = aimFire(me, l.heading, hitTol(l.d, 0.7)); out.turret = f.turret; out.fire = f.fire; }
  else out.turret = me.turret + 3;
  return out;
}
