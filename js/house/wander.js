// wander: drives to random open spots. Fires straight at the enemy when it sees it (no leading), and slows down while
// it does. Heads for the middle when the zone is about to reach it.
const P = tune({ speed: 0.7, engaged: 0.1, tol: 1 });
let field, goal = -1, stuck;
function setup(game) { initMap(game); field = new Field(); stuck = new Stuck(); }
function pickGoal() {
  for (;;) {
    const i = Math.floor(Math.random() * W * H);
    if (OPEN[i]) return i;
  }
}
function tick(view) {
  const me = view.me, e = view.enemy;
  const z = zoneAt(view.tick + 60);
  if (!inZone(me, z, 1)) goal = nearestOpen({ x: W / 2 + (Math.random() - 0.5) * 4, y: H / 2 + (Math.random() - 0.5) * 4 });
  else if (goal < 0 || dist(me, centre(goal)) < 1 || !inZone(centre(goal), zoneAt(view.tick + 200), 0.5)) {
    do goal = pickGoal(); while (view.tick > R.zone_start - 200 && !inZone(centre(goal), zoneAt(view.tick + 200), 1));
  }
  let out;
  if (stuck.check(view, true)) out = { body: stuck.dir, drive: -0.6 };
  else {
    const p = field.to(goal).next(me, 4);
    out = driveTo(me, ang(p.x - me.x, p.y - me.y), e ? P.engaged : P.speed, false);
  }
  if (e) {
    const f = aimFire(me, ang(e.x - me.x, e.y - me.y), hitTol(dist(me, e), P.tol));
    out.turret = f.turret; out.fire = f.fire;
  } else out.turret = me.hull;
  return out;
}
