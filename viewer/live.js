// The page of a match that is still being played (the data has `live`): a line above the page that says so, and a
// headline that doesn't call a winner. It runs after viewer.js, which draws everything else from the same data.
(() => {
  const D = JSON.parse(document.getElementById("data").textContent);
  const L = D.live;
  if (!L) return;
  const played = L.played;
  const bar = document.createElement("div");
  bar.setAttribute("role", "status");
  bar.style.cssText = "padding:10px 16px;background:var(--fill-2);border-bottom:1px solid var(--hair);font:500 13px/18px var(--ui);color:var(--t1)";
  const put = (text, tone) => {
    const s = document.createElement("span");
    s.textContent = text;
    if (tone) s.style.color = tone;
    bar.appendChild(s);
  };
  put(played ? `In progress · round ${played} of ${L.of} played` : `In progress · no round of ${L.of} played yet`);
  if (L.paused) put(` · paused: ${L.paused.why} (since ${L.paused.since})`, "var(--pearl)");
  put(` · latest record ${L.last}`, "var(--t3)");
  document.body.insertBefore(bar, document.body.firstChild);

  if (!played) {
    const cap = document.querySelector("#main .cap");
    const note = document.querySelector("#main .note");
    if (cap) cap.textContent = "No round has been played yet";
    if (note) note.textContent = `${D.sides[0].name} and ${D.sides[1].name} are still working on their scripts.`;
    return;
  }
  // viewer.js ends the last round it shows with a verdict; with rounds to come that is the score so far.
  const head = document.getElementById("headline");
  const fix = () => {
    const m = /^A drawn match, (\d+)–(\d+)$/.exec(head.textContent);
    if (!m) return;
    const [a, b] = [+m[1], +m[2]];
    head.textContent = a === b ? `Level at ${a}–${b} after round ${played}` : `${D.sides[a > b ? 0 : 1].name} leads ${Math.max(a, b)}–${Math.min(a, b)} after round ${played}`;
  };
  new MutationObserver(fix).observe(head, { childList: true, characterData: true, subtree: true });
  fix();
})();
