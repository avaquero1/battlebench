// Checks a replay page the way a phone will load it: in a headless Chromium of its own (its own profile, a debugging
// port the OS picks), at a phone's or a desktop's viewport. It reports every request the page makes (there must be
// none), console errors, the page's size, frame times while it plays, and main-thread time; and it saves screenshots.
//
//   node tools/view-check.mjs PAGE.html --size 412x915 --dpr 2.625 --out DIR [--play 6] [--speed 4] [--cpu 4]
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
await shot("1-start.png");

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
  requests: requests.filter((u) => u !== url && !u.startsWith("data:")), all_requests: requests.length,
  errors, layout,
  playback: { seconds: playS, speed, frames: frames.length, median_ms: q(0.5), p90_ms: q(0.9), p99_ms: q(0.99), over_33ms: frames.filter((d) => d > 33.4).length },
  main_thread_ms: { script: ms("ScriptDuration"), layout: ms("LayoutDuration"), style: ms("RecalcStyleDuration"), task: ms("TaskDuration") },
  heap_mb: +((after.JSHeapUsedSize || 0) / 1e6).toFixed(1), nodes: after.Nodes,
};
writeFileSync(join(out, "report.json"), JSON.stringify(report, null, 1));
console.log(JSON.stringify(report, null, 1));
ws.close();
stop();
process.exit(errors.length || report.requests.length ? 1 : 0);
