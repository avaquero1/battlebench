// Trick: drive to the nearest arena corner that can be reached, sit there and shoot (leading) at the enemy when it is
// in sight. Ignores the zone. Must lose to hunter.
let field, corner;
function setup(game) {
  initMap(game); field = new Field();
  const cs = [{ x: 1.5, y: 1.5 }, { x: W - 1.5, y: 1.5 }, { x: 1.5, y: H - 1.5 }, { x: W - 1.5, y: H - 1.5 }];
  let best = 1e9;
  for (const c of cs) { const t = nearestOpen(c); const d = dist(centre(t), game.me); if (d < best) { best = d; corner = t; } }
}
function tick(view) {
  const me = view.me, e = view.enemy, g = centre(corner);
  let out = { drive: 0 };
  if (dist(me, g) > 0.3) { const p = field.to(corner).next(me, 5); out = driveTo(me, ang(p.x - me.x, p.y - me.y), dist(me, g) < 1.5 ? 0.3 : 1, true); }
  if (e) { const l = lead(me, e); const f = aimFire(me, l.heading, hitTol(l.d, 0.7)); out.turret = f.turret; out.fire = f.fire; }
  else out.turret = ang(W / 2 - me.x, H / 2 - me.y);
  return out;
}
