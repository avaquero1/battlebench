// Checks a replay page the way a phone will load it: in a headless Chromium of its own (its own profile, a debugging
// port the OS picks), at a phone's or a desktop's viewport. It reports every request the page makes (there must be
// none), console errors, the page's size, frame times while it plays, and main-thread time; and it saves screenshots.
//
//   node tools/view-check.mjs PAGE.html --size 412x915 --dpr 2.625 --out DIR [--play 6] [--speed 4] [--cpu 4] [--round N] [--end]
//
// It reports the top bar too: any two of its parts that overlap, a part cut off by the screen, and the round scores
// shown (--round N opens round N first, so the rounds before it count as seen; --end then plays that round's last battle
// to its end, so that round's score shows too), and any part of the score card that runs
// past its edge. An overlap, a cut or a spill fails the check.
//
// A page with no playback (the stat sheet) gets a screenshot of the whole page, closed and with every <details> open,
// and the same report of requests, console errors and layout.
//
// --cpu N slows the CPU N times (Chromium's throttling), to stand in for a slower phone. Frame times from a headless
// browser on a desktop are a sanity check, not a phone's numbers.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync, mkdirSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const args = process.argv.slice(2);
const opt = (k, d) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : d; };
const page = resolve(args.find((a) => !a.startsWith("--") && !args[args.indexOf(a) - 1]?.startsWith("--")) || "");
const [W, H] = opt("--size", "412x915").split("x").map(Number);
const dpr = +opt("--dpr", "2");
const out = resolve(opt("--out", "view-check"));
const playS = +opt("--play", "6");
const speed = +opt("--speed", "4");
const cpu = +opt("--cpu", "1");
const round = +opt("--round", "0");
const toEnd = args.includes("--end");
const mobile = W < 820;
mkdirSync(out, { recursive: true });

const profile = mkdtempSync(join(tmpdir(), "bb-view-check-"));
const browser = spawn(process.env.CHROMIUM || "chromium", [
  "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
  "--disable-extensions", "--disable-background-networking", "--disable-sync", "--mute-audio", "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });
const stop = () => { try { browser.kill("SIGTERM"); } catch {} };
process.on("exit", () => { stop(); try { rmSync(profile, { recursive: true, force: true }); } catch {} });

const wsUrl = await new Promise((ok, fail) => {
  let buf = "";
  const t = setTimeout(() => fail(new Error("chromium did not start")), 20000);
  browser.stderr.on("data", (d) => {
    buf += d;
    const m = buf.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) { clearTimeout(t); ok(m[1]); }
  });
});
const port = new URL(wsUrl).port;
const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((ok) => ws.addEventListener("open", ok));
let id = 0;
const waits = new Map(), handlers = [];
ws.addEventListener("message", (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && waits.has(msg.id)) { const w = waits.get(msg.id); waits.delete(msg.id); msg.error ? w.fail(new Error(msg.error.message)) : w.ok(msg.result); }
  else if (msg.method) handlers.forEach((h) => h(msg));
});
const cdp = (method, params = {}) => new Promise((ok, fail) => { const i = ++id; waits.set(i, { ok, fail }); ws.send(JSON.stringify({ id: i, method, params })); });
const evaluate = async (expr) => (await cdp("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true })).result.value;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const shot = async (name) => {
  const { data } = await cdp("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(out, name), Buffer.from(data, "base64"));
};

const requests = [], errors = [];
handlers.push((m) => {
  if (m.method === "Network.requestWillBeSent") requests.push(m.params.request.url.slice(0, 120));
  if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
  if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") errors.push(m.params.args.map((a) => a.value ?? a.description).join(" "));
  if (m.method === "Log.entryAdded" && m.params.entry.level === "error") errors.push(m.params.entry.text);
});
await cdp("Network.enable");
await cdp("Runtime.enable");
await cdp("Log.enable");
await cdp("Page.enable");
await cdp("Performance.enable");
await cdp("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: dpr, mobile });
if (mobile) await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
if (cpu > 1) await cdp("Emulation.setCPUThrottlingRate", { rate: cpu });
const url = pathToFileURL(page).href;
const loaded = new Promise((ok) => handlers.push((m) => m.method === "Page.loadEventFired" && ok()));
await cdp("Page.navigate", { url });
await loaded;
await sleep(800);
// --round N opens round N first (its key), so the rounds before it are seen: their dots and scores show
if (round > 0) {
  await evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "${round}", bubbles: true }))`);
  await sleep(300);
}
// --end opens the round's last battle (the last pip) and steps to its last tick, as a viewer who watched it would
if (toEnd && (await evaluate(`!!document.getElementById("play")`))) {
  await evaluate(`(() => { [...document.querySelectorAll("#pips button.pip")].pop().click();
    for (let i = 0; i < 400; i++) document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true })); })()`);
  await sleep(300);
}
await shot("1-start.png");

// A page with no playback (the stat sheet): one screenshot of the whole page, then one with every folded part open.
if (!(await evaluate(`!!document.getElementById("play")`))) {
  // the whole page at full scale, in slices (a PNG taller than about 16k pixels fails in Chromium): NAME-1.png, ...
  const full = async (name) => {
    const { cssContentSize: c } = await cdp("Page.getLayoutMetrics");
    const slice = Math.floor(15000 / dpr), files = [];
    for (let y = 0, n = 1; y < c.height; y += slice, n++) {
      const { data } = await cdp("Page.captureScreenshot", { format: "png", captureBeyondViewport: true, clip: { x: 0, y, width: c.width, height: Math.min(slice, c.height - y), scale: 1 } });
      writeFileSync(join(out, `${name}-${n}.png`), Buffer.from(data, "base64"));
      files.push(`${name}-${n}.png`);
    }
    return { height: Math.round(c.height), files };
  };
  const closed = await full("2-full");
  await evaluate(`document.querySelectorAll("details").forEach((d) => { d.open = true; })`);
  await sleep(300);
  const open = await full("3-open");
  const layout = await evaluate(`({ scrollW: document.documentElement.scrollWidth, innerW: innerWidth, scrollH: document.documentElement.scrollHeight, details: document.querySelectorAll("details").length,
    wider: [...document.querySelectorAll("body *")].filter((e) => e.getBoundingClientRect().right > innerWidth + 0.5).length, fonts: [...document.fonts].filter(f => f.status === "loaded").map(f => f.family) })`);
  const report = {
    page: page.split("/").pop(), bytes: statSync(page).size, viewport: `${W}x${H}@${dpr}`, kind: "no playback",
    requests: requests.filter((u) => u !== url.slice(0, 120) && !u.startsWith("data:")), all_requests: requests.length,
    errors, layout, screenshots: { closed, open },
  };
  writeFileSync(join(out, "report.json"), JSON.stringify(report, null, 1));
  console.log(JSON.stringify(report, null, 1));
  ws.close();
  stop();
  process.exit(errors.length || report.requests.length || layout.scrollW > layout.innerW ? 1 : 0);
}

// The top bar: any two of its visible parts that overlap (neither inside the other), and any part cut off by the screen.
const topCheck = `(() => {
  const els = [...document.querySelectorAll(".top *")].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden"; });
  const name = (e) => e.id ? "#" + e.id : e.className ? e.tagName.toLowerCase() + "." + String(e.className).split(" ")[0] : e.tagName.toLowerCase();
  const overlaps = [], cut = [];
  for (let i = 0; i < els.length; i++) {
    const a = els[i].getBoundingClientRect();
    if (a.left < -0.5 || a.right > innerWidth + 0.5) cut.push(name(els[i]));
    for (let j = i + 1; j < els.length; j++) {
      if (els[i].contains(els[j]) || els[j].contains(els[i])) continue;
      const b = els[j].getBoundingClientRect();
      const w = Math.min(a.right, b.right) - Math.max(a.left, b.left), h = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
      if (w > 0.5 && h > 0.5) overlaps.push(name(els[i]) + " / " + name(els[j]));
    }
  }
  const rounds = [...document.querySelectorAll("#pips .psc, #rounds .rsc")].map((e) => (e.closest(".pipw")?.querySelector(".pip") || e.closest(".pill")).textContent.replace(e.textContent, "").trim() + ": " + e.textContent).filter((t) => !t.endsWith(": "));
  // the score card: a part of it that runs past the card's own edge
  const card = document.getElementById("score")?.getBoundingClientRect();
  const spill = card ? [...document.querySelectorAll("#score *")].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && (r.right > card.right + 0.5 || r.left < card.left - 0.5); }).map(name) : [];
  return { overlaps, cut, spill, height: Math.round(document.querySelector(".top").getBoundingClientRect().height), round_scores: rounds };
})()`;
const top = await evaluate(topCheck);

const metric = async () => Object.fromEntries((await cdp("Performance.getMetrics")).metrics.map((m) => [m.name, m.value]));
const layout = await evaluate(`({ scrollW: document.documentElement.scrollWidth, innerW: innerWidth, canvas: [cv.width, cv.height, cv.style.width], fonts: [...document.fonts].filter(f => f.status === "loaded").map(f => f.family) })`);
const before = await metric();
// Play at the given speed and record every frame the page paints.
await evaluate(`(() => { window.__f = []; const loop = (t) => { __f.push(t); if (__f.length < 100000) requestAnimationFrame(loop); }; requestAnimationFrame(loop);
  document.querySelector(${JSON.stringify(mobile ? "#speed1" : "#speeds [data-s='" + speed + "']")});
  ${mobile ? `while (document.getElementById('speed1').textContent !== '${speed === 0.5 ? "½" : speed}×') document.getElementById('speed1').click();` : `document.querySelector("#speeds [data-s='${speed}']").click();`}
  document.getElementById('play').click(); })()`);
await sleep((playS * 1000) / 2);
await shot("2-playing.png");
await sleep((playS * 1000) / 2);
const after = await metric();
const frames = await evaluate(`(() => { document.getElementById('play').click(); const f = __f; const d = []; for (let i = 1; i < f.length; i++) d.push(f[i] - f[i - 1]); return d; })()`);
// Draw calls the page made: its canvas draws at most 30 times a second on a phone layout.
const sorted = [...frames].sort((a, b) => a - b);
const q = (p) => +(sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))] || 0).toFixed(1);
const ms = (k) => +(((after[k] || 0) - (before[k] || 0)) * 1000).toFixed(0);
// Seek through the events and the layers once, to see that nothing throws.
await evaluate(`(() => { const e = document.querySelector('.ev:not([hidden])'); if (e) e.click(); for (const b of document.querySelectorAll('#p-layers [data-l]')) b.click(); document.querySelector('#p-layers [data-v="0"]')?.click(); })()`);
await sleep(300);
await shot("3-layers.png");
await evaluate(`(() => { for (const b of document.querySelectorAll('#p-layers [data-l]')) b.click(); document.querySelector('#p-layers [data-v="-1"]')?.click(); document.querySelector('[data-r="1"]')?.click(); })()`);
await sleep(300);
if (mobile) {
  for (const p of ["changes", "stats"]) {
    await evaluate(`document.querySelector('#tabs [data-p="${p}"]').click()`);
    await sleep(250);
    await evaluate(`scrollTo(0, document.body.scrollHeight)`);
    await sleep(250);
    await shot(`4-${p}.png`);
  }
  await evaluate(`document.querySelector('#tabs [data-p="events"]').click(); scrollTo(0, 0)`);
} else {
  await shot("4-round2.png");
}
const report = {
  page: page.split("/").pop(), bytes: statSync(page).size, viewport: `${W}x${H}@${dpr}`, cpu_throttle: cpu,
  requests: requests.filter((u) => u !== url.slice(0, 120) && !u.startsWith("data:")), all_requests: requests.length,
  errors, layout, top,
  playback: { seconds: playS, speed, frames: frames.length, median_ms: q(0.5), p90_ms: q(0.9), p99_ms: q(0.99), over_33ms: frames.filter((d) => d > 33.4).length },
  main_thread_ms: { script: ms("ScriptDuration"), layout: ms("LayoutDuration"), style: ms("RecalcStyleDuration"), task: ms("TaskDuration") },
  heap_mb: +((after.JSHeapUsedSize || 0) / 1e6).toFixed(1), nodes: after.Nodes,
};
writeFileSync(join(out, "report.json"), JSON.stringify(report, null, 1));
console.log(JSON.stringify(report, null, 1));
ws.close();
stop();
process.exit(errors.length || report.requests.length || top.overlaps.length || top.cut.length || top.spill.length ? 1 : 0);
