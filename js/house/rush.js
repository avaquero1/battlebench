// rush: takes the shortest path to the enemy's start or the spot where it last saw it. In sight, it charges straight in
// and circles the enemy once it is close, a little slower. Aims most of the way (0.8) from the enemy toward the lead point
// and fires when its turret is on that. Heads for the middle
// when the zone is about to reach it.
const P = tune({ weave: 0, period: 25, close: 3, tol: 0.8, circle: 0.8, lead: 0.8 });
let field, target, stuck, side = 1;
function setup(game) { initMap(game); field = new Field(); stuck = new Stuck(); target = game.enemy; }
function tick(view) {
  const me = view.me, e = view.enemy, t = view.tick;
  if (e) target = { x: e.x, y: e.y };
  else if (dist(me, target) < 1.5) target = { x: W / 2, y: H / 2 };
  if (!inZone(me, zoneAt(t + 60), 1)) target = { x: W / 2, y: H / 2 };
  let out;
  if (stuck.check(view, true)) { out = { body: stuck.dir, drive: -0.6 }; side = -side; }
  else if (e && clear(me, e, 0.47)) {
    const d = dist(me, e), toE = ang(e.x - me.x, e.y - me.y);
    const h = d > P.close ? toE + P.weave * ((Math.floor(t / P.period) % 2) ? 1 : -1) : toE + 90 * side;
    out = { body: h, drive: d > P.close ? 1 : P.circle };
    const ahead = simTank(me, out.drive, h, 8);
    if (hitsWall(ahead[7].x, ahead[7].y, R.tank_radius + 0.1)) side = -side;
  } else {
    const p = field.to(nearestOpen(target)).next(me, 5);
    out = driveTo(me, ang(p.x - me.x, p.y - me.y), 1, false);
  }
  if (e) {
    // P.lead = 0: aim straight at the enemy; above 0, part of the way toward the lead point
    let a = ang(e.x - me.x, e.y - me.y);
    if (P.lead) a += P.lead * wrap(lead(me, e).heading - a);
    const f = aimFire(me, a, hitTol(dist(me, e), P.tol));
    out.turret = f.turret; out.fire = f.fire;
  } else out.turret = ang(target.x - me.x, target.y - me.y);
  return out;
}
