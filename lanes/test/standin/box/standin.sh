#!/bin/bash
# The stand-in's model part, inside the model's box (/work). BB_DO says what to do this turn.
cd /work || exit 1
prompt="$(cat)"
printf 'standin: %s %s: %s\n%s\n' "$BB_PHASE" "$BB_TURN" "$BB_DO" "$(printf '%s\n' "$prompt" | head -2)"
k="${BB_PHASE#break-}"
case "$BB_DO" in
  ok)
    if [ "$BB_PHASE" = build ]; then
      cp example/tank.js tank.js
      arena battle --vs still --map 3 > /dev/null && ls practice/
    else
      head -1 "rounds/$k/summary.md"
      head -c 120 "rounds/$k/map.json"; echo
      arena map --round "$k" | head -1
      arena ghost --round "$k" | head -1
      printf 'Round %s: %s\nChanged: a comment.\n' "$k" "$(head -1 "rounds/$k/summary.md")" > "notes/round-$k.md"
      printf '// changed in break %s\n' "$k" >> tank.js
    fi
    arena check | head -1
    budget ;;
  bad) printf 'function tick(view) {\n  return { drive: 1 \n' > tank.js; arena check | head -1 ;;
  stall) printf '// stalled\n' >> tank.js; exec sleep 1000 ;;
  idle) exec sleep 1000 ;;
  work) cp example/tank.js tank.js; while :; do budget | head -2 | tail -1; sleep 0.3; done ;;
  slow|money) printf '// slow\n' >> tank.js; while :; do budget | head -2 | tail -1; sleep 0.3; done ;;
esac
