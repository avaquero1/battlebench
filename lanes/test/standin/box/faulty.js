// The stand-in's faulty script: the example, with two errors, a soft stop and a hard stop in each round, after the
// load check's 200 ticks. For the report's Running column (tests/diagnostics.rs).
let goal;

function setup(game) {
  goal = { x: game.width / 2, y: game.height / 2 };
}

function headingTo(from, to) {
  return Math.atan2(to.y - from.y, to.x - from.x) * 180 / Math.PI;
}

function tick(view) {
  if (view.tick === 210 || view.tick === 260) throw new Error("a planned error");
  if (view.tick === 300) for (;;) {}                // the soft stop: out of ops
  if (view.tick === 350) "x".repeat(1 << 24);       // the hard stop: the VM restarts
  const me = view.me;
  const orders = { drive: 0.6, body: headingTo(me, goal) };
  if (Math.hypot(goal.x - me.x, goal.y - me.y) < 2) orders.drive = 0;
  if (view.last.some(e => e.type === "bump")) orders.body = me.hull + 90;
  const e = view.enemy;
  if (e) {
    orders.turret = headingTo(me, e);
    orders.fire = me.reload === 0;
  }
  return orders;
}
