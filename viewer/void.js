// The page of a match that was stopped or voided after it played a round (the data's label is "void"). viewer.js ends the
// last round it shows with "A drawn match, a–b" whenever there is no winner, and a void match has none: it was not a
// draw, it did not finish. This runs after viewer.js and says what happened instead, in the same place and with the
// same score. A match that was played to the end and ended level keeps its words.
(() => {
  const D = JSON.parse(document.getElementById("data").textContent);
  if (D.label !== "void" || D.live) return;
  const head = document.getElementById("headline");
  const fix = () => {
    const m = /^A drawn match, (\d+)–(\d+)$/.exec(head.textContent);
    if (!m) return;
    head.textContent = `${D.stopped ? "Stopped" : "Void"} at ${m[1]}–${m[2]}`;
  };
  new MutationObserver(fix).observe(head, { childList: true, characterData: true, subtree: true });
  fix();
})();
