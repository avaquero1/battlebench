// Battle Bench v1 house bots: the shared helpers. Every house bot is this file followed by its own part (src/house.rs
// joins them). Units are the API's: tiles, tiles per tick, degrees (0 = +x, 90 = +y).
"use strict";
const D2R = Math.PI / 180;
let G, R, W, H, OPEN, NB, ZONE_FINAL;

function initMap(game) {
  G = game; R = game.rules; W = game.width; H = game.height;
  ZONE_FINAL = R.zone_final;
  OPEN = new Uint8Array(W * H);
  for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) OPEN[y * W + x] = game.walls[y][x] === "." ? 1 : 0;
  // 8 neighbours per tile (no corner cutting), -1 where there is none
  NB = new Int32Array(W * H * 8).fill(-1);
  for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) {
    if (!OPEN[y * W + x]) continue;
    let k = 0;
    for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) {
      if (!dx && !dy) continue;
      const nx = x + dx, ny = y + dy;
      if (!isOpen(nx, ny)) continue;
      if (dx && dy && (!isOpen(nx, y) || !isOpen(x, ny))) continue;
      NB[(y * W + x) * 8 + k++] = ny * W + nx;
    }
  }
}

function isOpen(tx, ty) { return tx >= 0 && ty >= 0 && tx < W && ty < H && OPEN[ty * W + tx] === 1; }
function tileOf(p) { return Math.floor(p.y) * W + Math.floor(p.x); }
function centre(i) { return { x: (i % W) + 0.5, y: ((i / W) | 0) + 0.5 }; }
function ang(dx, dy) { return Math.atan2(dy, dx) / D2R; }
function wrap(a) { a %= 360; if (a > 180) a -= 360; if (a <= -180) a += 360; return a; }
function dist(a, b) { return Math.hypot(a.x - b.x, a.y - b.y); }
function clamp(v, lo, hi) { return v < lo ? lo : v > hi ? hi : v; }

// The safe area after tick t (the engine's zone_at, in tiles).
function zoneAt(t) {
  const len = R.zone_end - R.zone_start;
  const f = clamp(t - R.zone_start, 0, len);
  const dx = ZONE_FINAL[0] * f / len, dy = ZONE_FINAL[1] * f / len;
  return { x1: dx, y1: dy, x2: W - dx, y2: H - dy };
}
function inZone(p, z, m) { return p.x >= z.x1 + m && p.x <= z.x2 - m && p.y >= z.y1 + m && p.y <= z.y2 - m; }

// Does a circle at (x, y) with radius r touch a wall tile?
function hitsWall(x, y, r) {
  const x0 = Math.floor(x - r), x1 = Math.floor(x + r), y0 = Math.floor(y - r), y1 = Math.floor(y + r);
  for (let ty = y0; ty <= y1; ty++) for (let tx = x0; tx <= x1; tx++) {
    if (isOpen(tx, ty)) continue;
    const cx = clamp(x, tx, tx + 1), cy = clamp(y, ty, ty + 1);
    if ((cx - x) * (cx - x) + (cy - y) * (cy - y) < r * r) return true;
  }
  return false;
}

// Is the straight line a-b free of wall tiles? A grid walk; a line through a wall's corner counts as blocked.
function sight(a, b) {
  let x = Math.floor(a.x), y = Math.floor(a.y);
  const tx = Math.floor(b.x), ty = Math.floor(b.y);
  const dx = b.x - a.x, dy = b.y - a.y;
  const sx = dx > 0 ? 1 : -1, sy = dy > 0 ? 1 : -1;
  const ix = dx !== 0 ? Math.abs(1 / dx) : Infinity, iy = dy !== 0 ? Math.abs(1 / dy) : Infinity;
  let mx = dx !== 0 ? (dx > 0 ? x + 1 - a.x : a.x - x) * ix : Infinity;
  let my = dy !== 0 ? (dy > 0 ? y + 1 - a.y : a.y - y) * iy : Infinity;
  for (let n = 0; n < 200; n++) {
    if (!isOpen(x, y)) return false;
    if (x === tx && y === ty) return true;
    if (Math.abs(mx - my) < 1e-9) {
      if (!isOpen(x + sx, y) || !isOpen(x, y + sy)) return false;
      x += sx; y += sy; mx += ix; my += iy;
    } else if (mx < my) { x += sx; mx += ix; } else { y += sy; my += iy; }
  }
  return true;
}

// Can a tank drive straight from a to b? Three parallel lines: the centre and both sides.
function clear(a, b, r) {
  const d = dist(a, b);
  if (d < 1e-6) return true;
  const nx = -(b.y - a.y) / d * r, ny = (b.x - a.x) / d * r;
  return sight(a, b) && sight({ x: a.x + nx, y: a.y + ny }, { x: b.x + nx, y: b.y + ny })
    && sight({ x: a.x - nx, y: a.y - ny }, { x: b.x - nx, y: b.y - ny });
}

// A distance field over tiles from one goal tile (breadth-first, 8 neighbours). Recomputed only when the goal moves.
function Field() { this.dist = new Int32Array(W * H); this.queue = new Int32Array(W * H); this.goal = -1; }
Field.prototype.to = function (goal) {
  if (goal === this.goal) return this;
  this.goal = goal;
  const dist = this.dist, q = this.queue;
  dist.fill(-1);
  if (goal < 0 || !OPEN[goal]) return this;
  let head = 0, tail = 0;
  dist[goal] = 0; q[tail++] = goal;
  while (head < tail) {
    const c = q[head++], d = dist[c] + 1, b = c * 8;
    for (let k = 0; k < 8; k++) {
      const n = NB[b + k];
      if (n < 0) break;
      if (dist[n] < 0) { dist[n] = d; q[tail++] = n; }
    }
  }
  return this;
};
// The farthest point down the field (up to `look` steps) that the tank can drive to in a straight line.
Field.prototype.next = function (me, look) {
  let c = tileOf(me);
  if (c < 0 || c >= W * H || this.dist[c] < 0) return centre(this.goal);
  let best = null;
  for (let s = 0; s < look; s++) {
    if (this.dist[c] === 0) break;
    let nb = -1, bd = this.dist[c];
    for (let k = 0; k < 8; k++) {
      const n = NB[c * 8 + k];
      if (n < 0) break;
      if (this.dist[n] >= 0 && this.dist[n] < bd) { bd = this.dist[n]; nb = n; }
    }
    if (nb < 0) break;
    c = nb;
    const p = centre(c);
    if (best === null || clear(me, p, 0.47)) best = p; else break;
  }
  return best || centre(this.goal);
};

// Nearest open tile to a point (spiral search).
function nearestOpen(p) {
  const cx = clamp(Math.floor(p.x), 0, W - 1), cy = clamp(Math.floor(p.y), 0, H - 1);
  for (let r = 0; r < 40; r++) for (let dy = -r; dy <= r; dy++) for (let dx = -r; dx <= r; dx++) {
    if (Math.max(Math.abs(dx), Math.abs(dy)) !== r) continue;
    if (isOpen(cx + dx, cy + dy)) return (cy + dy) * W + cx + dx;
  }
  return -1;
}

// Orders that drive toward a heading: forward when it is ahead, in reverse when it is behind (if allowed), else turn
// in place first.
function driveTo(me, heading, speed, reverseOk) {
  const err = wrap(heading - me.hull);
  if (reverseOk && Math.abs(err) > 120) {
    const back = wrap(heading + 180 - me.hull);
    return { body: me.hull + back, drive: Math.abs(back) < 30 ? -speed : 0 };
  }
  const a = Math.abs(err);
  return { body: heading, drive: a < 25 ? speed : a < 60 ? speed * 0.4 : 0 };
}

// A tank's next n positions under fixed orders, by the rules of design 1.5 (walls stop it, no sliding).
function simTank(s, drive, body, n) {
  let x = s.x, y = s.y, h = s.hull, v = s.speed;
  const out = [];
  const target = drive >= 0 ? drive * R.speed_ahead : drive * R.speed_reverse;
  for (let k = 0; k < n; k++) {
    if (body !== undefined) h += clamp(wrap(body - h), -R.hull_turn, R.hull_turn);
    const up = (v === 0 || Math.sign(v) === Math.sign(target)) && Math.abs(target) > Math.abs(v);
    const rate = up ? R.accel : R.decel;
    v += clamp(target - v, -rate, rate);
    const nx = x + Math.cos(h * D2R) * v, ny = y + Math.sin(h * D2R) * v;
    if (hitsWall(nx, ny, R.tank_radius)) v = 0; else { x = nx; y = ny; }
    out.push({ x, y });
  }
  return out;
}

// Where to aim at a tank (`e`) from `me` so that a shell fired this tick meets it. `pred(k)` gives the enemy's
// position k ticks from now; the default is straight-line motion at its current speed and heading.
function lead(me, e, pred) {
  const mx = me.x + Math.cos(me.hull * D2R) * me.speed, my = me.y + Math.sin(me.hull * D2R) * me.speed;
  pred = pred || function (k) {
    return { x: e.x + Math.cos(e.hull * D2R) * e.speed * k, y: e.y + Math.sin(e.hull * D2R) * e.speed * k };
  };
  // the shell is R.muzzle + R.shell_speed * k from my position after k more ticks; the enemy has moved k + 1 times
  let p = pred(1);
  for (let k = 0; k < 120; k++) {
    p = pred(k + 1);
    if (Math.hypot(p.x - mx, p.y - my) <= R.muzzle + R.shell_speed * k) break;
  }
  return { x: p.x, y: p.y, heading: ang(p.x - mx, p.y - my), d: Math.hypot(p.x - mx, p.y - my) };
}

// Turn the turret toward `heading`; fire when it will point there within `tol` degrees after this tick's turn.
function aimFire(me, heading, tol) {
  const diff = wrap(heading - me.turret);
  const after = Math.abs(diff) <= R.turret_turn ? 0 : Math.abs(diff) - R.turret_turn;
  return { turret: heading, fire: me.reload === 0 && after <= tol };
}

// The angle within which a shell still hits a tank at distance d.
function hitTol(d, frac) { return Math.atan((R.tank_radius + R.shell_radius) * frac / Math.max(d, 0.5)) / D2R; }

// The point where a shell flying from s along heading h bursts on a wall (to know how far it can reach).
function shellReach(s, h) {
  const ux = Math.cos(h * D2R), uy = Math.sin(h * D2R);
  for (let d = 0.1; d < 50; d += 0.1) if (hitsWall(s.x + ux * d, s.y + uy * d, R.shell_radius)) return d;
  return 50;
}

// Stuck: no progress for a while while driving. Returns true while the bot should back out.
function Stuck() { this.last = null; this.since = 0; this.until = -1; this.dir = 0; }
Stuck.prototype.check = function (view, wanted) {
  const me = view.me;
  if (view.tick < this.until) return true;
  const bumped = view.last.some(function (h) { return h.type === "bump"; });
  if (!wanted || !this.last || dist(me, this.last) > 0.3) { this.last = { x: me.x, y: me.y }; this.since = view.tick; }
  if (bumped && view.tick - this.since > 8 || view.tick - this.since > 40) {
    this.until = view.tick + 12; this.dir = me.hull + 150 + Math.random() * 60;
    this.last = null;
    return true;
  }
  return false;
};

// A bot's tuning numbers: its defaults, changed by globalThis.TUNE when a tuning run sets it.
function tune(defaults) { const t = globalThis.TUNE || {}; for (const k in t) defaults[k] = t[k]; return defaults; }

