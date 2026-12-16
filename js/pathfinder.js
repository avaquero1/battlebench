// The calibration workload of design 2.5: a path search over the whole arena every tick (breadth-first, 8 neighbours,
// no corner cutting), from the goal to every open tile, then a step downhill. It also aims, leads a little and fires.
// `REPS` (default 1) repeats the search, so `battlebench calibrate` can measure what one search costs.
const REPS = globalThis.REPS || 1;
let W, H, open, dist, queue, lastSeen = null, enemyStart;
function setup(game) {
  W = game.width; H = game.height;
  open = new Uint8Array(W * H);
  for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) open[y * W + x] = game.walls[y][x] === "." ? 1 : 0;
  dist = new Int32Array(W * H);
  queue = new Int32Array(W * H);
  enemyStart = game.enemy;
}
function search(gx, gy) {
  dist.fill(-1);
  let head = 0, tail = 0;
  const g = gy * W + gx;
  dist[g] = 0; queue[tail++] = g;
  while (head < tail) {
    const c = queue[head++], cx = c % W, cy = (c / W) | 0, d = dist[c] + 1;
    for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) {
      if (!dx && !dy) continue;
      const nx = cx + dx, ny = cy + dy;
      if (nx < 0 || ny < 0 || nx >= W || ny >= H) continue;
      const n = ny * W + nx;
      if (!open[n] || dist[n] >= 0) continue;
      if (dx && dy && (!open[cy * W + nx] || !open[ny * W + cx])) continue;
      dist[n] = d; queue[tail++] = n;
    }
  }
}
function tick(view) {
  const me = view.me, e = view.enemy;
  if (e) lastSeen = { x: e.x, y: e.y };
  const goal = lastSeen || enemyStart;
  for (let i = 0; i < REPS; i++) search(Math.floor(goal.x), Math.floor(goal.y));
  // step to the neighbour tile with the smallest distance
  const tx = Math.floor(me.x), ty = Math.floor(me.y);
  let best = null, bd = 1e9;
  for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) {
    const nx = tx + dx, ny = ty + dy;
    if (nx < 0 || ny < 0 || nx >= W || ny >= H) continue;
    const d = dist[ny * W + nx];
    if (d >= 0 && d < bd) { bd = d; best = { x: nx + 0.5, y: ny + 0.5 }; }
  }
  const out = { drive: 0.8 };
  if (best) out.body = Math.atan2(best.y - me.y, best.x - me.x) * 180 / Math.PI;
  if (e) {
    const lead = Math.hypot(e.x - me.x, e.y - me.y) / 0.4;
    const ex = e.x + Math.cos(e.hull * Math.PI / 180) * e.speed * lead;
    const ey = e.y + Math.sin(e.hull * Math.PI / 180) * e.speed * lead;
    out.turret = Math.atan2(ey - me.y, ex - me.x) * 180 / Math.PI;
    out.fire = me.reload === 0;
    if (Math.hypot(e.x - me.x, e.y - me.y) < 5) out.drive = -0.5;
  } else {
    out.turret = out.body;
  }
  return out;
}
