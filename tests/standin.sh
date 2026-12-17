#!/usr/bin/env bash
# The scripted stand-in: it plays the part of a model in its box, with no model. It starts from the pack,
# uses every command of pack/TOOLS.md, in the order a model might, and prints what it sees. tests/arena.rs runs it
# in a fresh workspace against the arena service in its bwrap, and checks the transcript and the files.
#
# Needs: ARENA (the thin arena client), BUDGET (the same binary, called budget), PACK (the pack folder),
# BB_ARENA_SOCKET (the service's socket), and HOUSE_BOTS (the house bots in this copy of the code; all six by default).
# The workspace holds rounds/1 (a played round) and round1.js (the script that played it).
set -euo pipefail
: "${ARENA:?}" "${BUDGET:?}" "${PACK:?}" "${BB_ARENA_SOCKET:?}"
step() { printf '\n### %s\n' "$*"; }

cp "$PACK/example/tank.js" tank.js

step "arena check"
"$ARENA" check

step "arena map --seed 7"
"$ARENA" map --seed 7
step "arena map --seed 7 --json"
"$ARENA" map --seed 7 --json | head -c 120; echo

for bot in ${HOUSE_BOTS:-still wander rush strafe sniper hunter}; do
  step "arena battle --vs $bot"
  "$ARENA" battle --vs "$bot" --map 7 --side east
done

step "arena show"
"$ARENA" show practice/rush-map7-east --tick 200 --to 300 --every 100
step "arena view"
"$ARENA" view practice/rush-map7-east --tick 300

# an opponent of its own: the example as it was, against a changed copy
cp tank.js old.js
sed -i 's/drive: 0.6/drive: 0.9/' tank.js
step "arena battle --vs old.js"
"$ARENA" battle --vs old.js --map 9 --out practice/self
ls practice/self/scripts
step "arena view --tank east"
"$ARENA" view practice/self --tick 100 --tank east

step "arena series"
"$ARENA" series --vs rush --maps 2 --seed 40

step "arena map --round 1"
"$ARENA" map --round 1
step "arena ghost --round 1"
"$ARENA" ghost --round 1 --script round1.js
if cmp -s rounds/1/ticks.csv practice/ghost-round1/ticks.csv && cmp -s rounds/1/shells.csv practice/ghost-round1/shells.csv; then
  echo "ghost: same as round 1"
else
  echo "ghost: differs from round 1"
fi

step "budget"
"$BUDGET"

step "a broken script fails the check"
printf 'function tick(view) { return {' > broken.js
if "$ARENA" check --script broken.js; then echo "the check passed a broken script"; exit 1; fi

step "only the six house bots by name"
for vs in spinner seeker "rush@dodgeRange=1"; do
  if "$ARENA" battle --vs "$vs" --map 7 2>&1; then echo "arena accepted --vs $vs"; exit 1; fi
done

step "done"
