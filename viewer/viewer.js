"use strict";
// Battle Bench replay page: plays one match from the data packed into this page (see src/viewer.rs). One canvas draws
// the arena; it draws only while something moves. The DOM changes only when a shown value changes.
(() => {
  const D = JSON.parse(document.getElementById("data").textContent);
  const $ = (id) => document.getElementById(id);
  const COL = ["#F2E6D3", "#B9A8EE"]; // side A (Pearl), side B (Lilac)
  const RGB = ["242,230,211", "185,168,238"];
  const TPS = 20; // ticks per second

  // ---- Unpacking (src/viewer.rs `pack`) ----
  const DIG = new Int8Array(128).fill(0);
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_".split("").forEach((c, i) => (DIG[c.charCodeAt(0)] = i));
  function unpack(s) {
    const out = [];
    let z = 0, m = 1;
    for (let i = 0; i < s.length; i++) {
      const d = DIG[s.charCodeAt(i)];
      z += (d & 31) * m;
      if (d & 32) m *= 32;
      else { out.push(z % 2 ? -(z + 1) / 2 : z / 2); z = 0; m = 1; }
    }
    return out;
  }
  function sums(s, wrap) {
    const a = unpack(s), r = new Int32Array(a.length);
    let v = 0;
    for (let i = 0; i < a.length; i++) {
      v += a[i];
      if (wrap) v = ((v % 3600) + 3600) % 3600;
      r[i] = v;
    }
    return r;
  }
  const clock = (tick) => {
    const s = Math.max(0, tick) / TPS;
    return `${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, "0")}`;
  };
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const short = (s) => (s.length > 18 ? s.slice(0, 17) + "…" : s);
  const store = {
    get(k, d) { try { const v = localStorage.getItem("bb-" + k); return v == null ? d : JSON.parse(v); } catch { return d; } },
    set(k, v) { try { localStorage.setItem("bb-" + k, JSON.stringify(v)); } catch {} },
  };

  // ---- One round, unpacked once when it is opened ----
  function prep(r) {
    const R = { r, n: r.n, west: r.west, rules: r.rules };
    R.tank = r.tanks.map((t) => ({ x: sums(t.x), y: sums(t.y), h: sums(t.h, true), tu: sums(t.tu, true), a: sums(t.a) }));
    R.sideOf = (t) => (t === 0 ? r.west : 1 - r.west); // tank (0 = west) -> side (0 = A)
    R.tankOf = (s) => (s === r.west ? 0 : 1);
    const W = r.rules.w, H = r.rules.h;
    R.W = W; R.H = H;
    R.wall = new Uint8Array(W * H);
    r.rows.forEach((row, y) => { for (let x = 0; x < W; x++) if (row[x] === "#") R.wall[y * W + x] = 1; });
    // Sight per tick and how much of the round so far was in sight.
    R.sees = new Uint8Array(R.n);
    R.seenSum = new Int32Array(R.n);
    let si = 0, on = 0, acc = 0;
    for (let i = 0; i < R.n; i++) {
      while (si < r.sight.length && r.sight[si] <= i) { on ^= 1; si++; }
      R.sees[i] = on;
      acc += on;
      R.seenSum[i] = acc;
    }
    // Shells: [owner tank, fired, x, y, heading, ended, end x, end y, hit, damage].
    R.shells = r.shells.map((s) => ({ t: s[0], f: s[1], x: s[2] / 1000, y: s[3] / 1000, c: Math.cos((s[4] / 10) * Math.PI / 180), s: Math.sin((s[4] / 10) * Math.PI / 180), e: s[5] < 0 ? R.n : s[5], ex: s[6] / 1000, ey: s[7] / 1000, hit: s[8], dmg: s[9] }));
    R.fired = [[], []];
    R.hitsBy = [[], []];
    for (const s of R.shells) { R.fired[s.t].push(s.f); if (s.hit) R.hitsBy[s.t].push(s.e); }
    R.hitsBy.forEach((a) => a.sort((p, q) => p - q));
    R.hits = r.events.filter((e) => e[1] === "hit").map((e) => ({ tick: e[0], tank: e[2], dmg: e[3] }));
    // Marks per tank.
    R.marks = r.marks.map((m) => ({ t: sums(m.t), x: sums(m.x), y: sums(m.y), s: unpack(m.s) }));
    R.speed = r.rules.shell / 1000;
    return R;
  }
  const count = (a, t) => { // how many values in sorted `a` are <= t
    let lo = 0, hi = a.length;
    while (lo < hi) { const m = (lo + hi) >> 1; if (a[m] <= t) lo = m + 1; else hi = m; }
    return lo;
  };
  function zoneAt(R, t) {
    const z = R.rules, len = z.ze - z.zs;
    const f = Math.min(len, Math.max(0, Math.floor(t) - z.zs));
    const dx = Math.floor((z.zf[0] * f) / len) / 1000, dy = Math.floor((z.zf[1] * f) / len) / 1000;
    return [dx, dy, R.W - dx, R.H - dy];
  }
  // What a tank can see: rays through the tile grid until a wall or the edge.
  function sightPoly(R, x, y) {
    const pts = [], N = 240;
    for (let i = 0; i < N; i++) {
      const a = (i / N) * Math.PI * 2, dx = Math.cos(a), dy = Math.sin(a);
      let tx = Math.floor(x), ty = Math.floor(y);
      const sx = dx > 0 ? 1 : -1, sy = dy > 0 ? 1 : -1;
      const ddx = Math.abs(1 / dx), ddy = Math.abs(1 / dy);
      let mx = (dx > 0 ? tx + 1 - x : x - tx) * ddx, my = (dy > 0 ? ty + 1 - y : y - ty) * ddy, d = 0;
      for (let k = 0; k < 120; k++) {
        if (mx < my) { d = mx; mx += ddx; tx += sx; } else { d = my; my += ddy; ty += sy; }
        if (tx < 0 || ty < 0 || tx >= R.W || ty >= R.H || R.wall[ty * R.W + tx]) break;
      }
      pts.push(x + dx * d, y + dy * d);
    }
    return pts;
  }

  // ---- State ----
  const phoneMQ = matchMedia("(max-width: 820px)");
  let phone = phoneMQ.matches;
  let R = null, cur = 0, k = 0, playing = false, speed = store.get("speed", 1), raf = 0, last = 0, lastDraw = 0;
  const watched = new Set();
  const layers = Object.assign({ trails: true, sight: true, marks: true, zone: true, view: -1 }, store.get("layers", {}));
  const cv = $("cv"), ctx = cv.getContext("2d");
  let S = 1, dpr = 1, cw = 0, ch = 0, staticCv = null, hatch = null, sightCache = { key: "", pts: null };
  let trackW = 1, armW = 1;

  // Arena point -> CSS pixel on the canvas. The phone turns the arena 90° clockwise.
  const P = (x, y) => (phone ? [(R.H - y) * S, x * S] : [x * S, y * S]);
  const ROT = () => (phone ? Math.PI / 2 : 0);

  // ---- Page frame ----
  const sides = D.sides;
  const nameOf = (s) => sides[s].name;
  const date = (D.ended || D.created || "").slice(0, 10);
  $("meta").textContent = [D.test ? "test deal" : "bb1", `Match ${D.id}`, date, D.environment].filter(Boolean).join(" · ");
  document.title = `${nameOf(0)} vs ${nameOf(1)} · Battle Bench`;
  $("app").hidden = false;

  if (!D.rounds.length) {
    $("main").innerHTML = `<div class="card" style="padding:18px"><div class="cap">No rounds were played</div><p class="note" style="margin-top:8px">${esc(nameOf(0))}: ${esc(sides[0].label || "")} · ${esc(nameOf(1))}: ${esc(sides[1].label || "")}. The match is ${esc(D.label || "")}${D.error ? ": " + esc(D.error) : ""}.</p></div>`;
    return;
  }

  // D.rounds has one entry a battle: round r.k, battle r.b of r.nb, the battle's winner and the round's (r.rw).
  // A page made before rounds had battles has neither nb nor rw: each round is one battle and its winner is the round's.
  const nbOf = (r) => r.nb || 1;
  const rwOf = (r) => (r.nb ? r.rw : r.winner);
  const lastOfRound = (r) => (r.b || 1) === nbOf(r);
  const firstOf = (n) => D.rounds.findIndex((r) => r.k === n);
  function scoreBefore(i, withThis) {
    const sc = [0, 0];
    D.rounds.forEach((r, j) => { if ((j < i || (withThis && j === i)) && lastOfRound(r) && rwOf(r) != null) sc[rwOf(r)]++; });
    return sc;
  }
  const ended = () => watched.has(k);
  const known = (i) => i < k || watched.has(i);
  const roundNos = [...new Set(D.rounds.map((r) => r.k))];
  // a round is known once its last battle is
  const roundKnown = (n) => { const j = D.rounds.findLastIndex((r) => r.k === n); return j >= 0 && known(j); };
  const roundOf = (n) => D.rounds[D.rounds.findLastIndex((r) => r.k === n)];
  const pipCls = (w) => (w == null ? "d" : w ? "b" : "a");
  // a round of several battles on points, side A first: "2–1", a draw "1½–1½" (r.rp is in halves: a win 2, a draw 1)
  const ptxt = (h) => (h % 2 ? `${Math.floor(h / 2) || ""}½` : `${h / 2}`);
  const rscore = (r) => (r && r.rp ? `${ptxt(r.rp[0])}–${ptxt(r.rp[1])}` : "");
  const scored = D.rounds.some((r) => r.rp);

  function renderRounds() {
    const dotOf = (w) => (w != null ? `<span class="dot ${w ? "b" : "a"}"></span>` : `<span class="dot" style="background:var(--t3)"></span>`);
    const here = D.rounds[k];
    // the battles of the round on screen, when a round has several
    const battles = nbOf(here) > 1 ? D.rounds.map((r, i) => [r, i]).filter(([r]) => r.k === here.k) : [];
    $("rounds").innerHTML = roundNos.map((n) => {
      const dot = roundKnown(n) ? dotOf(rwOf(roundOf(n))) : "";
      const sc = roundKnown(n) ? rscore(roundOf(n)) : "";
      return `<button class="pill${n === here.k ? " on" : ""}" data-r="${firstOf(n)}">Round ${n}${dot}${sc ? `<span class="rsc">${sc}</span>` : ""}</button>`;
    }).join("") + (battles.length ? `<span class="bsep" aria-hidden="true"></span>` + battles.map(([r, i]) =>
      `<button class="pill bat${i === k ? " on" : ""}" data-r="${i}">Battle ${r.b}${known(i) ? dotOf(r.winner) : ""}</button>`).join("") : "");
    $("pips").innerHTML = Array.from({ length: D.of }, (_, i) => {
      const n = i + 1, j = firstOf(n);
      // with battles on points, each round's score sits under its pip once the round is known
      const under = (sc) => (scored ? `<span class="psc">${sc}</span>` : "");
      if (j < 0) return scored ? `<span class="pipw"><span class="pip" aria-hidden="true">${n}</span>${under("")}</span>` : `<span class="pip" aria-hidden="true">${n}</span>`;
      const w = roundKnown(n) ? pipCls(rwOf(roundOf(n))) : "";
      const cls = n === here.k ? `${w} live` : w;
      const sc = roundKnown(n) ? rscore(roundOf(n)) : "";
      const pip = `<button class="pip ${cls}" data-r="${j}" aria-label="Round ${n}${sc ? `, ${sc} on battle points` : ""}">${n}</button>`;
      return scored ? `<span class="pipw">${pip}${under(sc)}</span>` : pip;
    }).join("") + (battles.length ? `<span class="bsep" aria-hidden="true"></span>` + battles.map(([r, i]) =>
      `<button class="pip bat ${known(i) ? pipCls(r.winner) : ""}${i === k ? " live" : ""}" data-r="${i}" aria-label="Battle ${r.b} of round ${r.k}">B${r.b}</button>`).join("") : "");
    const sc = scoreBefore(k, ended());
    const last = k === D.rounds.length - 1 && ended();
    let head;
    if (last) head = D.winner == null ? `A drawn match, ${sc[0]}–${sc[1]}` : `${nameOf(D.winner)} wins ${Math.max(...sc)}–${Math.min(...sc)}`;
    else if (sc[0] + sc[1] === 0 && k === 0) head = "The first round";
    else if (sc[0] === sc[1]) head = `Level at ${sc[0]}–${sc[1]}`;
    else { const w = sc[0] > sc[1] ? 0 : 1; head = `${nameOf(w)} leads ${sc[w]}–${sc[1 - w]}`; }
    $("headline").textContent = head;
    $("bestof").textContent = D.of === 5 ? "Best of five" : `Best of ${D.of}`;
    $("startside").textContent = `${short(nameOf(0))} starts ${R.west === 0 ? "west" : "east"} this round`;
    $("roundof").textContent = `Round ${R.r.k} of ${D.of}${nbOf(R.r) > 1 ? ` · battle ${R.r.b} of ${nbOf(R.r)}` : ""}`;
  }

  // Side cards (desktop side panel, the phone's Stats tab) and the phone's two rows above the arena.
  const live = { arm: [[], []], num: [[], []], shots: [], hits: [], seen: [], last: {} };
  function renderSides() {
    live.arm = [[], []]; live.num = [[], []];
    $("sidecards").innerHTML = [0, 1].map((s) => {
      const sd = sides[s], c = s ? "b" : "a", tk = R.tankOf(s), st = R.r.stats[tk];
      const won = scoreBefore(k, ended())[s];
      const cost = sd.house ? "house bot · no model, no cost" : `$${sd.usd.toFixed(2)}${sd.plan ? " on paper · plan" : ""} · ${dur(sd.time_s)} this match`;
      return `<div class="card"><div class="who"><span class="dot ${c}"></span><h3>${esc(sd.name)}</h3>${sd.effort ? `<span class="eff">${esc(sd.effort)}</span>` : "<span></span>"}<div class="sub">${esc(sd.how)} · ${won} round${won === 1 ? "" : "s"} won</div></div>
        <div class="arm"><div class="bar"><i class="${c}" data-arm="${s}"></i></div><span class="num" data-num="${s}">${R.rules.armour}</span></div>
        <div class="stats"><span>Shots <b data-shots="${s}">0</b></span><span>Hits <b data-hits="${s}">0</b></span><span>In sight <b data-seen="${s}">0%</b> so far</span></div>
        <div class="cost">${esc(cost)}</div>
        <div class="cost">ops a tick: median ${fmtOps(st.ops_median)} · largest ${fmtOps(st.ops_max)} · errors ${st.errors}</div></div>`;
    }).join("");
    $("duo").innerHTML = [0, 1].map((s) => {
      const sd = sides[s], c = s ? "b" : "a";
      return `<span class="dot ${c}"></span><span class="nm">${esc(sd.name)}${sd.effort ? ` <span>· ${esc(sd.effort)}</span>` : ""}</span><div class="bar"><i class="${c}" data-arm="${s}"></i></div><span class="num" data-num="${s}">${R.rules.armour}</span>`;
    }).join("");
    document.querySelectorAll("[data-arm]").forEach((e) => live.arm[+e.dataset.arm].push(e));
    document.querySelectorAll("[data-num]").forEach((e) => live.num[+e.dataset.num].push(e));
    live.shots = [0, 1].map((s) => document.querySelector(`[data-shots="${s}"]`));
    live.hits = [0, 1].map((s) => document.querySelector(`[data-hits="${s}"]`));
    live.seen = [0, 1].map((s) => document.querySelector(`[data-seen="${s}"]`));
    live.last = {};
  }
  const dur = (s) => (s >= 3600 ? `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min` : s >= 60 ? `${Math.round(s / 60)} min` : `${Math.round(s)} s`);
  const fmtOps = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)} M` : n >= 1e3 ? `${Math.round(n / 1e3)} k` : `${n}`);
  const setText = (el, key, v) => { if (el && live.last[key] !== v) { el.textContent = v; live.last[key] = v; } };

  function renderChanges() {
    const r = R.r;
    const rows = [0, 1].map((s) => {
      const c = r.changes[s], sd = sides[s], cl = s ? "b" : "a";
      if (!c) return `<div class="chg"><span class="dot ${cl}"></span>${esc(sd.name)} <span class="mono">house bot · never changes</span></div>`;
      let what;
      if (c.lines != null) what = `${c.lines} lines from the build`;
      else if (c.same) what = "no change";
      else if (c.plus != null) what = `+${c.plus} −${c.minus} lines`;
      else what = "no script";
      const flags = (c.flags || []).map((f) => `<div class="flag">${esc(flagText(f))}</div>`).join("");
      const note = c.note ? `<p class="q">“${esc(c.note)}”</p>` : r.k > 1 ? `<p class="q t3">No note.</p>` : "";
      return `<div class="chg"><span class="dot ${cl}"></span>${esc(sd.name)} <span class="mono">${esc(what)}</span></div>${flags}${note}`;
    });
    $("p-changes").innerHTML = `<div class="cap">${r.k === 1 ? "The build, before round 1" : `Changed before round ${r.k}`}</div>${rows.join("")}`;
  }
  const flagText = (f) => ({ time: "hit the time limit", money: "hit the money limit", stall: "stalled", window: "out of plan window", cap: "capped by the plan's nightly share" })[f] || f;

  // Events of the round, newest first; each row shows once playback reaches it.
  let evRows = [];
  function renderEvents() {
    const r = R.r, list = [];
    const tag = (tk) => `<b>${esc(short(nameOf(R.sideOf(tk))))}</b>`;
    if (r.rules.zs < R.n) list.push([r.rules.zs, "The zone starts closing", ""]);
    if (r.rules.ze < R.n) list.push([r.rules.ze, "The zone reaches the middle square", ""]);
    const sight = r.events.filter((e) => e[1] === "sight-gained" || e[1] === "sight-lost");
    let warnings = 0;
    for (const e of r.events) {
      const [t, ty] = e;
      if (ty === "hit") list.push([t, `${tag(e[5])} hit ${esc(short(nameOf(R.sideOf(e[2]))))}`, `−${e[3]} · ${e[4]} left`]);
      else if (ty === "zone") list.push([t, `${tag(e[2])} outside the zone`, `−${e[3]} · ${e[5]} left`]);
      else if (ty === "destroyed") list.push([t, `${tag(e[2])} destroyed`, ""]);
      else if (ty === "end") list.push([t, e[2] >= 0 ? `${tag(e[2])} wins the ${nbOf(R.r) > 1 ? "battle" : "round"}` : "A draw", `${esc(e[3] || "")}${e[2] >= 0 ? ` · by ${e[4]}` : ""}`]);
      else if (ty === "error") list.push([t, `${tag(e[2])}’s script failed: ${esc(e[3])}`, ""]);
      else if (ty === "warning" && warnings++ < 10) list.push([t, `${tag(e[2])}’s script: ${esc(e[3])}`, ""]);
      else if (ty === "sight-gained" || ty === "sight-lost") {
        // Glimpses shorter than half a second are left out of the list (the arena still shows them).
        const i = sight.indexOf(e), next = sight[i + 1];
        if (next && next[0] - t < 10) continue;
        const prev = sight[i - 1];
        if (ty === "sight-gained" && prev && t - prev[0] < 10 && sight[i - 2]) continue;
        list.push([t, ty === "sight-gained" ? "The tanks see each other" : "They lose sight of each other", ""]);
      }
    }
    list.sort((a, b) => b[0] - a[0]);
    $("p-events").innerHTML = list.length
      ? list.map(([t, txt, right]) => `<button class="ev" data-t="${t}" hidden><span class="mono">${clock(t)}</span><span>${txt}</span><span class="mono">${right}</span></button>`).join("") + `<div class="empty" id="ev-empty">Nothing yet.</div>`
      : `<div class="empty">Nothing happened this round.</div>`;
    evRows = Array.from($("p-events").querySelectorAll(".ev")).map((el) => ({ el, t: +el.dataset.t, shown: false }));
    live.evEmpty = $("ev-empty");
  }

  function renderLayers() {
    const b = (key, label) => `<button class="pill${layers[key] ? " on" : ""}" data-l="${key}" aria-pressed="${!!layers[key]}">${label}</button>`;
    const v = (val, label) => `<button class="pill${layers.view === val ? " on" : ""}" data-v="${val}" aria-pressed="${layers.view === val}">${esc(label)}</button>`;
    const html = `<div class="cap">Layers</div><div class="lay">${b("trails", "Trails")}${b("sight", "Sight line")}${b("marks", "Script marks")}${b("zone", "Zone")}</div>
      <div class="cap">What one tank could see</div><div class="lay">${v(-1, "Both")}${v(0, short(nameOf(0)))}${v(1, short(nameOf(1)))}</div>`;
    $("p-layers").innerHTML = html;
    if (pop) pop.innerHTML = html;
  }
  let pop = null;

  // ---- Track and armour chart (drawn once a round; only their playheads move) ----
  function renderTrack() {
    const r = R.r, max = r.rules.max, X = (t) => ((t / max) * 1000).toFixed(1);
    let s = `<rect x="${X(r.rules.zs)}" y="12" width="${(((r.rules.ze - r.rules.zs) / max) * 1000).toFixed(1)}" height="22" rx="3" fill="rgba(244,242,249,.05)"/>`;
    s += `<rect x="${X(r.rules.ze)}" y="12" width="${(((max - r.rules.ze) / max) * 1000).toFixed(1)}" height="22" rx="3" fill="rgba(244,242,249,.08)"/>`;
    s += `<rect x="0" y="22" width="1000" height="2" rx="1" fill="rgba(244,242,249,.14)"/><rect x="0" y="22" width="${X(R.n)}" height="2" rx="1" fill="rgba(244,242,249,.32)"/>`;
    for (const sh of R.shells) {
      const side = R.sideOf(sh.t), up = side === 0;
      s += `<rect x="${X(sh.f)}" y="${up ? 14 : 26}" width="1.6" height="6" fill="${COL[side]}" opacity=".75"/>`;
      if (sh.hit) s += `<circle cx="${X(sh.e)}" cy="${up ? 7 : 39}" r="2.6" fill="${COL[side]}"/>`;
    }
    $("tracksvg").innerHTML = s;
  }
  function drawArmour() {
    const c = $("armcv"), w = c.clientWidth, h = c.clientHeight;
    armW = w;
    if (!w) return;
    const d = Math.min(2, devicePixelRatio || 1);
    c.width = Math.round(w * d); c.height = Math.round(h * d);
    const g = c.getContext("2d"), r = R.r, max = r.rules.max, top = r.rules.armour;
    g.setTransform(d, 0, 0, d, 0, 0);
    g.fillStyle = "rgba(244,242,249,.04)";
    g.fillRect((r.rules.zs / max) * w, 0, w, h);
    g.strokeStyle = "rgba(244,242,249,.06)"; g.lineWidth = 1;
    for (const f of [0.25, 0.5, 0.75]) { g.beginPath(); g.moveTo(0, Math.round(h * f) + 0.5); g.lineTo(w, Math.round(h * f) + 0.5); g.stroke(); }
    for (const s of [1, 0]) {
      const a = R.tank[R.tankOf(s)].a;
      g.strokeStyle = COL[s]; g.lineWidth = 1.5; g.beginPath();
      const y = (v) => 3 + (1 - v / top) * (h - 6) + (s ? 1.5 : 0);
      g.moveTo(0, y(top));
      for (let i = 0; i < R.n; i++) { if (i === 0 || a[i] !== a[i - 1]) { const x = (i / max) * w; g.lineTo(x, y(i ? a[i - 1] : top)); g.lineTo(x, y(a[i])); } }
      g.lineTo((R.n / max) * w, y(a[R.n - 1]));
      g.stroke();
    }
  }

  // ---- The arena ----
  function resize() {
    if (!R) return;
    const box = $("inner"), bw = box.clientWidth;
    if (!bw) return;
    let w, h;
    if (phone) { w = bw; h = (bw * R.W) / R.H; }
    else {
      const maxH = Math.max(240, innerHeight - 290);
      w = Math.min(bw, (maxH * R.W) / R.H); h = (w * R.H) / R.W;
    }
    dpr = Math.min(2, devicePixelRatio || 1);
    cw = Math.round(w); ch = Math.round(h);
    cv.style.width = cw + "px"; cv.style.height = ch + "px";
    cv.width = Math.round(cw * dpr); cv.height = Math.round(ch * dpr);
    S = cw / (phone ? R.H : R.W);
    buildStatic();
    trackW = $("track").clientWidth || 1;
    drawArmour();
    draw();
  }
  function buildStatic() {
    staticCv = document.createElement("canvas");
    staticCv.width = cv.width; staticCv.height = cv.height;
    const g = staticCv.getContext("2d");
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    const grad = g.createLinearGradient(0, 0, cw, ch);
    grad.addColorStop(0, "#100E18"); grad.addColorStop(1, "#0B0A11");
    g.fillStyle = grad; g.fillRect(0, 0, cw, ch);
    // A faint dot at each tile corner.
    g.fillStyle = "rgba(244,242,249,.10)";
    const dot = Math.max(1, S * 0.08);
    for (let x = 1; x < R.W; x++) for (let y = 1; y < R.H; y++) { const [px, py] = P(x, y); g.fillRect(px - dot / 2, py - dot / 2, dot, dot); }
    // Walls: raised tiles with a lit top edge (the top on screen), in whole device pixels so joined tiles show no seams.
    g.setTransform(1, 0, 0, 1, 0, 0);
    const Q = (x, y) => P(x, y).map((v) => Math.round(v * dpr));
    const lit = Math.max(1, Math.round(S * 0.07 * dpr)), shade = Math.max(1, Math.round(S * 0.1 * dpr));
    for (let y = 0; y < R.H; y++) for (let x = 0; x < R.W; x++) {
      if (!R.wall[y * R.W + x]) continue;
      const [ax, ay] = Q(x, y), [bx, by] = Q(x + 1, y + 1);
      const l = Math.min(ax, bx), t = Math.min(ay, by), w = Math.abs(bx - ax), h = Math.abs(by - ay);
      g.fillStyle = "#1F1B2C"; g.fillRect(l, t, w, h);
      const open = (dx, dy) => { const X = x + dx, Y = y + dy; return X < 0 || Y < 0 || X >= R.W || Y >= R.H ? false : !R.wall[Y * R.W + X]; };
      // Which arena neighbour is above / below on screen.
      const up = phone ? open(-1, 0) : open(0, -1), down = phone ? open(1, 0) : open(0, 1);
      if (up) { g.fillStyle = "rgba(244,242,249,.20)"; g.fillRect(l, t, w, lit); }
      if (down) { g.fillStyle = "rgba(0,0,0,.35)"; g.fillRect(l, t + h - shade, w, shade); }
    }
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    // Starts and the zone's last square.
    g.setLineDash([3, 4]); g.lineWidth = 1;
    R.r.starts.forEach((st) => {
      const [px, py] = P(st[0] / 1000, st[1] / 1000);
      g.strokeStyle = "rgba(244,242,249,.22)"; g.beginPath(); g.arc(px, py, S * 0.75, 0, Math.PI * 2); g.stroke();
    });
    const zf = R.rules.zf.map((v) => v / 1000);
    const [a1, b1] = P(zf[0], zf[1]), [a2, b2] = P(zf[2], zf[3]);
    g.strokeStyle = "rgba(244,242,249,.08)";
    g.strokeRect(Math.min(a1, a2) + 0.5, Math.min(b1, b2) + 0.5, Math.abs(a2 - a1), Math.abs(b2 - b1));
    g.setLineDash([]);
    // The hatch for outside the zone.
    const hc = document.createElement("canvas"), hs = Math.round(10 * dpr);
    hc.width = hc.height = hs;
    const hg = hc.getContext("2d");
    hg.strokeStyle = "rgba(244,242,249,.09)"; hg.lineWidth = Math.max(1, dpr);
    hg.beginPath(); hg.moveTo(0, hs); hg.lineTo(hs, 0); hg.moveTo(-hs / 2, hs / 2); hg.lineTo(hs / 2, -hs / 2); hg.moveTo(hs / 2, hs * 1.5); hg.lineTo(hs * 1.5, hs / 2); hg.stroke();
    hatch = ctx.createPattern(hc, "repeat");
    glow = [0, 1].map((s) => {
      const c = document.createElement("canvas"), n = Math.max(8, Math.round(S * 2.4 * dpr));
      c.width = c.height = n;
      const gg = c.getContext("2d"), rg = gg.createRadialGradient(n / 2, n / 2, 0, n / 2, n / 2, n / 2);
      rg.addColorStop(0, `rgba(${RGB[s]},.38)`); rg.addColorStop(1, `rgba(${RGB[s]},0)`);
      gg.fillStyle = rg; gg.fillRect(0, 0, n, n);
      return c;
    });
    tagW = {};
  }
  let glow = [null, null], tagW = {};

  function at(arr, i, f) { // a value between tick i and i + 1
    const a = arr[i], b = arr[Math.min(R.n - 1, i + 1)];
    return a + (b - a) * f;
  }
  function angAt(arr, i, f) {
    const a = arr[i], b = arr[Math.min(R.n - 1, i + 1)];
    let d = b - a;
    if (d > 1800) d -= 3600; else if (d < -1800) d += 3600;
    return ((a + d * f) / 10) * Math.PI / 180;
  }

  function draw() {
    if (!R || !staticCv) return;
    const t = cur, i = Math.min(R.n - 1, Math.floor(t)), f = Math.min(1, t - i);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(staticCv, 0, 0);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    // The zone: outside dimmed and hatched, a dashed edge.
    if (layers.zone && i >= R.rules.zs) {
      const z = zoneAt(R, t);
      const [a1, b1] = P(z[0], z[1]), [a2, b2] = P(z[2], z[3]);
      const l = Math.min(a1, a2), tp = Math.min(b1, b2), w = Math.abs(a2 - a1), h = Math.abs(b2 - b1);
      ctx.beginPath(); ctx.rect(0, 0, cw, ch); ctx.rect(l, tp, w, h);
      ctx.fillStyle = "rgba(7,6,11,.45)"; ctx.fill("evenodd");
      ctx.fillStyle = hatch; ctx.fill("evenodd");
      ctx.setLineDash([5, 4]); ctx.strokeStyle = "rgba(244,242,249,.45)"; ctx.lineWidth = 1;
      ctx.strokeRect(l + 0.5, tp + 0.5, w - 1, h - 1); ctx.setLineDash([]);
    }
    const pos = [0, 1].map((tk) => [at(R.tank[tk].x, i, f) / 1000, at(R.tank[tk].y, i, f) / 1000]);
    // One tank's own view: everything it can't see is darkened.
    if (layers.view >= 0) {
      const tk = R.tankOf(layers.view), key = `${k}:${tk}:${i}`;
      if (sightCache.key !== key) { sightCache = { key, pts: sightPoly(R, R.tank[tk].x[i] / 1000, R.tank[tk].y[i] / 1000) }; }
      const p = sightCache.pts;
      ctx.beginPath(); ctx.rect(0, 0, cw, ch);
      for (let j = 0; j < p.length; j += 2) { const [sx, sy] = P(p[j], p[j + 1]); j ? ctx.lineTo(sx, sy) : ctx.moveTo(sx, sy); }
      ctx.closePath();
      ctx.fillStyle = "rgba(4,3,8,.62)"; ctx.fill("evenodd");
    }
    // Trails: the last three seconds, fading.
    if (layers.trails) {
      for (let tk = 0; tk < 2; tk++) {
        const s = R.sideOf(tk), X = R.tank[tk].x, Y = R.tank[tk].y, from = Math.max(0, i - 60);
        ctx.lineWidth = Math.max(1, S * 0.07); ctx.lineCap = "round";
        for (let seg = 0; seg < 3; seg++) {
          const a = from + Math.floor(((i - from) * seg) / 3), b = from + Math.floor(((i - from) * (seg + 1)) / 3);
          if (b <= a) continue;
          ctx.strokeStyle = `rgba(${RGB[s]},${[0.07, 0.16, 0.3][seg]})`;
          ctx.beginPath();
          for (let j = a; j <= b; j++) { const [sx, sy] = P(X[j] / 1000, Y[j] / 1000); j === a ? ctx.moveTo(sx, sy) : ctx.lineTo(sx, sy); }
          ctx.stroke();
        }
      }
    }
    // The sight line.
    if (layers.sight && R.sees[i]) {
      const [x1, y1] = P(...pos[0]), [x2, y2] = P(...pos[1]);
      ctx.setLineDash([3, 5]); ctx.strokeStyle = "rgba(244,242,249,.28)"; ctx.lineWidth = 1;
      ctx.beginPath(); ctx.moveTo(x1, y1); ctx.lineTo(x2, y2); ctx.stroke(); ctx.setLineDash([]);
    }
    // Script marks: what each script chose to draw this tick.
    if (layers.marks) {
      ctx.font = "400 10px 'Geist Mono', ui-monospace, monospace"; ctx.textBaseline = "middle";
      for (let tk = 0; tk < 2; tk++) {
        const m = R.marks[tk], s = R.sideOf(tk);
        const lo = lowerBound(m.t, i);
        ctx.strokeStyle = `rgba(${RGB[s]},.8)`; ctx.fillStyle = `rgba(${RGB[s]},.8)`; ctx.lineWidth = 1.2;
        for (let j = lo; j < m.t.length && m.t[j] === i; j++) {
          const [sx, sy] = P(m.x[j] / 1000, m.y[j] / 1000), r = 4;
          ctx.beginPath(); ctx.moveTo(sx - r, sy); ctx.lineTo(sx + r, sy); ctx.moveTo(sx, sy - r); ctx.lineTo(sx, sy + r); ctx.stroke();
          const txt = R.r.texts[m.s[j]];
          if (txt) ctx.fillText(txt, sx + 6, sy - 7);
        }
      }
    }
    // Shells: small lights with short tails.
    ctx.lineCap = "round";
    for (const sh of R.shells) {
      if (sh.f > t || sh.e <= t) continue;
      const d = Math.max(0, t - sh.f) * R.speed;
      const x = sh.x + sh.c * d, y = sh.y + sh.s * d, tail = Math.min(d, 0.9);
      const [hx, hy] = P(x, y), [tx, ty] = P(x - sh.c * tail, y - sh.s * tail), s = R.sideOf(sh.t);
      ctx.strokeStyle = `rgba(${RGB[s]},.35)`; ctx.lineWidth = Math.max(1.5, S * 0.12);
      ctx.beginPath(); ctx.moveTo(tx, ty); ctx.lineTo(hx, hy); ctx.stroke();
      ctx.fillStyle = "#fff"; ctx.beginPath(); ctx.arc(hx, hy, Math.max(1.5, S * 0.1), 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = `rgba(${RGB[s]},.5)`; ctx.beginPath(); ctx.arc(hx, hy, Math.max(3, S * 0.22), 0, Math.PI * 2); ctx.fill();
    }
    // Tanks.
    for (let tk = 0; tk < 2; tk++) {
      const s = R.sideOf(tk), [px, py] = P(...pos[tk]), dead = R.tank[tk].a[i] <= 0;
      const hull = angAt(R.tank[tk].h, i, f) + ROT(), tur = angAt(R.tank[tk].tu, i, f) + ROT(), r = (R.rules.radius / 1000) * S;
      ctx.globalAlpha = dead ? 0.35 : 1;
      const gs = S * 2.4; ctx.drawImage(glow[s], px - gs / 2, py - gs / 2, gs, gs);
      ctx.save(); ctx.translate(px, py); ctx.rotate(hull);
      ctx.fillStyle = "#15121F"; ctx.strokeStyle = COL[s]; ctx.lineWidth = Math.max(1.2, S * 0.08);
      roundRect(-r * 1.05, -r * 0.8, r * 2.1, r * 1.6, r * 0.35); ctx.fill(); ctx.stroke();
      ctx.restore();
      ctx.save(); ctx.translate(px, py); ctx.rotate(tur);
      ctx.strokeStyle = COL[s]; ctx.lineWidth = Math.max(2, S * 0.16); ctx.lineCap = "round";
      ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo((R.rules.muzzle / 1000) * S, 0); ctx.stroke();
      ctx.fillStyle = COL[s]; ctx.beginPath(); ctx.arc(0, 0, r * 0.45, 0, Math.PI * 2); ctx.fill();
      ctx.restore();
      ctx.globalAlpha = 1;
    }
    // Hits: two rings and the damage.
    ctx.font = "600 12px Geist, system-ui, sans-serif"; ctx.textBaseline = "middle"; ctx.textAlign = "left";
    for (const h of R.hits) {
      const age = t - h.tick;
      if (age < 0 || age > 16) continue;
      const tk = h.tank, [px, py] = P(...pos[tk]), a = 1 - age / 16, r0 = (R.rules.radius / 1000) * S;
      ctx.strokeStyle = `rgba(244,242,249,${0.7 * a})`; ctx.lineWidth = 1.2;
      ctx.beginPath(); ctx.arc(px, py, r0 * (1.3 + age / 8), 0, Math.PI * 2); ctx.stroke();
      ctx.strokeStyle = `rgba(244,242,249,${0.35 * a})`;
      ctx.beginPath(); ctx.arc(px, py, r0 * (1.8 + age / 5), 0, Math.PI * 2); ctx.stroke();
      ctx.fillStyle = `rgba(244,242,249,${a})`; ctx.fillText(`−${h.dmg}`, px + r0 * 1.9, py - r0 * 1.4);
    }
    // Name tags under the tanks (level text on both layouts).
    ctx.font = "500 10.5px Geist, system-ui, sans-serif"; ctx.textAlign = "center";
    for (let tk = 0; tk < 2; tk++) {
      const s = R.sideOf(tk), [px, py] = P(...pos[tk]), label = short(nameOf(s));
      const w = tagW[label] || (tagW[label] = ctx.measureText(label).width + 14), y = py + S * 0.75 + 9;
      ctx.fillStyle = "rgba(7,6,11,.82)"; roundRect(px - w / 2, y - 8, w, 16, 8); ctx.fill();
      ctx.strokeStyle = `rgba(${RGB[s]},.5)`; ctx.lineWidth = 1; ctx.stroke();
      ctx.fillStyle = COL[s]; ctx.fillText(label, px, y + 0.5);
    }
    ctx.textAlign = "left";
    updateLive(i);
  }
  function lowerBound(a, v) { let lo = 0, hi = a.length; while (lo < hi) { const m = (lo + hi) >> 1; if (a[m] < v) lo = m + 1; else hi = m; } return lo; }
  function roundRect(x, y, w, h, r) {
    ctx.beginPath(); ctx.moveTo(x + r, y); ctx.arcTo(x + w, y, x + w, y + h, r); ctx.arcTo(x + w, y + h, x, y + h, r); ctx.arcTo(x, y + h, x, y, r); ctx.arcTo(x, y, x + w, y, r); ctx.closePath();
  }

  // The text and bars that follow playback: changed only when their value changes.
  function updateLive(i) {
    setText($("tnow"), "now", clock(cur));
    for (let s = 0; s < 2; s++) {
      const tk = R.tankOf(s), a = Math.max(0, R.tank[tk].a[i]);
      if (live.last["a" + s] !== a) {
        live.last["a" + s] = a;
        live.arm[s].forEach((e) => (e.style.transform = `scaleX(${a / R.rules.armour})`));
        live.num[s].forEach((e) => (e.textContent = a));
      }
      setText(live.shots[s], "s" + s, String(count(R.fired[tk], i)));
      setText(live.hits[s], "h" + s, String(count(R.hitsBy[tk], i)));
      setText(live.seen[s], "v" + s, `${Math.round((100 * R.seenSum[i]) / (i + 1))}%`);
    }
    let any = false;
    for (const row of evRows) {
      const show = row.t <= i;
      if (show !== row.shown) { row.el.hidden = !show; row.shown = show; }
      any = any || show;
    }
    if (live.evEmpty && live.lastAny !== any) { live.evEmpty.hidden = any; live.lastAny = any; }
    const x = (Math.min(cur, R.r.rules.max) / R.r.rules.max);
    $("thead").style.transform = `translateX(${(x * trackW).toFixed(1)}px)`;
    $("ahead").style.transform = `translateX(${(x * armW).toFixed(1)}px)`;
  }

  // ---- Playback ----
  const minGap = () => (phone ? 1000 / 30 - 3 : 0); // the phone draws at most 30 frames a second
  function frame(now) {
    raf = 0;
    if (!playing) return;
    const dt = Math.min(100, now - last);
    last = now;
    cur += (dt / 1000) * TPS * speed;
    if (cur >= R.n - 1) { cur = R.n - 1; finish(); }
    if (now - lastDraw >= minGap() || !playing) { draw(); lastDraw = now; }
    if (playing) raf = requestAnimationFrame(frame);
  }
  function finish() {
    setPlaying(false);
    if (!watched.has(k)) { watched.add(k); renderRounds(); renderSides(); live.last = {}; draw(); }
  }
  function setPlaying(p) {
    playing = p;
    $("playicon").setAttribute("d", p ? "M7 5h3.5v14H7zM13.5 5H17v14h-3.5z" : "M8 5.5v13l10.5-6.5z");
    $("play").setAttribute("aria-label", p ? "Pause" : "Play");
    if (p) {
      if (cur >= R.n - 1) cur = 0;
      last = performance.now();
      if (!raf) raf = requestAnimationFrame(frame);
    }
  }
  let pending = 0;
  const redraw = () => { if (!pending && !playing) pending = requestAnimationFrame(() => { pending = 0; draw(); }); };
  function seek(t) { cur = Math.max(0, Math.min(R.n - 1, t)); redraw(); if (cur >= R.n - 1 && !watched.has(k)) finish(); }
  function setSpeed(s) {
    speed = s; store.set("speed", s);
    document.querySelectorAll("#speeds .pill").forEach((b) => b.classList.toggle("on", +b.dataset.s === s));
    $("speed1").textContent = s === 0.5 ? "½×" : `${s}×`;
  }

  function openRound(i) {
    if (i < 0 || i >= D.rounds.length) return;
    setPlaying(false);
    k = i; R = prep(D.rounds[i]); cur = 0; sightCache = { key: "" };
    $("tend").textContent = ` / ${clock(R.n - 1)}`;
    $("armmeta").textContent = `Map ${R.r.k} · ${R.n} of ${R.r.rules.max} ticks · zone from ${clock(R.r.rules.zs)}`;
    renderRounds(); renderSides(); renderChanges(); renderEvents(); renderLayers(); renderTrack();
    resize();
  }

  // ---- Layout: the same parts, placed for a desktop or a phone ----
  function layout() {
    phone = phoneMQ.matches;
    const side = $("side"), stage = $("stage"), main = $("main");
    if (phone) {
      main.insertBefore($("score"), main.firstChild);
      main.insertBefore($("arenabox"), $("score").nextSibling);
      main.appendChild(side);
      side.insertBefore($("tabs"), side.firstChild);
      $("p-stats").appendChild($("armour"));
      document.body.appendChild($("ctrl"));
      showPanel(store.get("panel", "events"));
    } else {
      stage.insertBefore($("arenabox"), stage.firstChild);
      stage.insertBefore($("ctrl"), $("arenabox").nextSibling);
      stage.appendChild($("armour"));
      side.insertBefore($("score"), side.firstChild);
      document.querySelectorAll(".panel").forEach((p) => p.classList.remove("show"));
    }
    if (!pop) {
      pop = document.createElement("div");
      pop.className = "layers-pop glass"; pop.hidden = true;
      $("ctrl").appendChild(pop);
      renderLayers();
    }
    resize();
  }
  function showPanel(name) {
    store.set("panel", name);
    document.querySelectorAll("#tabs .pill").forEach((b) => b.classList.toggle("on", b.dataset.p === name));
    document.querySelectorAll(".panel").forEach((p) => p.classList.toggle("show", p.id === "p-" + name));
    if (name === "stats") requestAnimationFrame(() => { drawArmour(); draw(); });
  }

  // ---- Input ----
  $("play").onclick = () => setPlaying(!playing);
  $("speeds").onclick = (e) => { const b = e.target.closest("[data-s]"); if (b) setSpeed(+b.dataset.s); };
  $("speed1").onclick = () => setSpeed(speed === 0.5 ? 1 : speed === 1 ? 4 : 0.5);
  $("layersbtn").onclick = () => { pop.hidden = !pop.hidden; $("layersbtn").setAttribute("aria-expanded", String(!pop.hidden)); $("layersbtn").classList.toggle("on", !pop.hidden); };
  $("tabs").onclick = (e) => { const b = e.target.closest("[data-p]"); if (b) showPanel(b.dataset.p); };
  document.addEventListener("click", (e) => {
    const r = e.target.closest("[data-r]");
    if (r) return openRound(+r.dataset.r);
    const ev = e.target.closest(".ev");
    if (ev) { setPlaying(false); return seek(Math.max(0, +ev.dataset.t - 20)); }
    const l = e.target.closest("[data-l]");
    if (l) { layers[l.dataset.l] = !layers[l.dataset.l]; store.set("layers", layers); renderLayers(); return redraw(); }
    const v = e.target.closest("[data-v]");
    if (v) { layers.view = +v.dataset.v; store.set("layers", layers); renderLayers(); return redraw(); }
  });
  // The track: press and drag to seek. Its size is read once, at the press.
  let dragRect = null;
  const toTick = (e) => ((e.clientX - dragRect.left) / dragRect.width) * R.r.rules.max;
  $("track").addEventListener("pointerdown", (e) => {
    dragRect = $("track").getBoundingClientRect();
    $("track").setPointerCapture(e.pointerId);
    seek(toTick(e));
  });
  $("track").addEventListener("pointermove", (e) => { if (dragRect) seek(toTick(e)); });
  const endDrag = () => (dragRect = null);
  $("track").addEventListener("pointerup", endDrag);
  $("track").addEventListener("pointercancel", endDrag);
  document.addEventListener("keydown", (e) => {
    if (e.target.closest && e.target.closest("input,textarea")) return;
    if (e.key === " ") { e.preventDefault(); setPlaying(!playing); }
    else if (e.key === "ArrowRight") seek(cur + TPS);
    else if (e.key === "ArrowLeft") seek(cur - TPS);
    else if (/^[1-9]$/.test(e.key) && firstOf(+e.key) >= 0) openRound(firstOf(+e.key));
  });
  phoneMQ.addEventListener("change", layout);
  let rz = 0;
  addEventListener("resize", () => { clearTimeout(rz); rz = setTimeout(resize, 120); });
  document.addEventListener("visibilitychange", () => { if (document.hidden) setPlaying(false); });

  setSpeed(speed);
  R = prep(D.rounds[0]);
  layout();
  openRound(0);
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(() => { tagW = {}; draw(); });
})();
