#!/usr/bin/env bash
# The stand-in lane (lanes/README.md has the lane contract). Outside the box it does what a lane does: it writes the
# ledger (one made-up request a launch, more for `money`), and reports our side's failure (`void`), a refusal or a
# provider limit (`pause`). Inside the box, box/standin.sh does the model's part with the real `arena` and `budget`.
# What to do in each phase comes from plans/$BB_MODEL.txt: lines of `PHASE TURN WHAT` (TURN = main or retry).
set -u
here="$(cd "$(dirname "$0")" && pwd)" # lanes/test/metered runs this same file
plan="$here/plans/$BB_MODEL.txt"
what="$(awk -v p="$BB_PHASE" -v t="$BB_TURN" '$1 == p && $2 == t { print $3 }' "$plan" 2>/dev/null)"
what="${what:-ok}"
count="$BB_STATE/launches-$BB_PHASE-$BB_TURN"
n=$(( $(cat "$count" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$count"
# what a real lane writes about its harness (a wrapper lane, standin-b, has written its own already)
[ -e "$BB_STATE/lane-info.json" ] || printf '{"cli":"standin","version":"1"}\n' > "$BB_STATE/lane-info.json"
led() { printf '%s\n' "$1" >> "$BB_LEDGER"; }
req() { led '{"type":"request","model":"standin","effort":"none","tokens":{"input":2000,"output":400}}'; }
echo "standin lane: $BB_PHASE $BB_TURN launch $n: $what (resume $BB_RESUME)"
case "$what" in
  void) if [ "$n" = 1 ]; then led '{"type":"infra","what":"the stand-in plays a failure on our side"}'; exit 75; fi; what=ok ;;
  void-always) led "{\"type\":\"infra\",\"what\":\"the stand-in plays failure $n on our side\"}"; exit 75 ;;
  void2-bad)   # two failures on our side, then a script that fails the load check (its retry is the plan's next line)
    if [ "$n" -le 2 ]; then led "{\"type\":\"infra\",\"what\":\"the stand-in plays failure $n on our side\"}"; exit 75; fi
    what=bad ;;
  pause)
    if [ "$n" = 1 ]; then
      led "{\"type\":\"plan-limit\",\"status\":429,\"reset_unix\":$(( $(date +%s) + 2 ))}"
      sleep 30 & s=$!; trap 'kill "$s"; exit 0' INT; wait "$s"; exit 0
    fi
    what=ok ;;
  # a provider limit the lane exits on at once, as Codex ends its turn ~0.1 s after the 429 (tests/hook.rs): `hold-exit`
  # the plan's window running out (a hold of the match), `pause-exit` a limit that resets 2 s later (a pause)
  hold-exit|pause-exit)
    if [ "$n" = 1 ]; then
      if [ "$what" = hold-exit ]; then
        led '{"type":"plan-limit","status":429,"reset_unix":null,"hold":true,"code":"usage_limit_reached","why":"429 usage_limit_reached (the stand-in)"}'
      else
        led "{\"type\":\"plan-limit\",\"status\":429,\"reset_unix\":$(( $(date +%s) + 2 ))}"
      fi
      echo "standin lane: the provider's limit; the CLI ends its turn"; exit 1
    fi
    what=ok ;;
  refuse) led '{"type":"refused","why":"the stand-in plays a refusal"}'; echo "I will not do this task."; exit 0 ;;
  # a request whose token counts never came (a cut stream, with the proxy's estimate), then a script that fails the
  # check: the side's cost is a lower bound
  no-usage) led '{"type":"request","model":"standin","effort":"none","tokens":{},"partial":true,"usage":"missing","estimate":{"input":2000,"output":1000}}'; what=bad ;;
  # a cut stream whose estimate alone passes the money limit ($2 at test_price): the runner cuts the turn for money
  estimated) led '{"type":"request","model":"standin","effort":"none","tokens":{},"partial":true,"usage":"missing","estimate":{"input":200000,"output":0}}'; what=stall ;;
  work-once) if [ "$n" = 1 ]; then what=work; else what=ok; fi ;;
  # the proxy refused the turn's first request for a tool the lane doesn't give (the model set its CLI's settings to add
  # it, review #7): a `blocked` line and no `infra`, and the CLI ends the turn on the 400, as Claude Code and Codex do
  blocked) led '{"type":"blocked","why":"provider-side or built-in tool advisor_20260301 (advisor)"}'; echo "API Error: 400 refused"; exit 1 ;;
  # the lane writes its CLI's settings into home/ (home-write.js, the real lanes' helpers), then plays `ok`. `home`: a
  # link the model left there (`link-home` in the build) refuses it, the side's own failure. `home-full`: the write fails
  # for the host's reason (a file size limit of 0 on this write alone, as a full disk): ours, a void
  home|home-full)
    lim=unlimited; [ "$what" = home-full ] && lim=0
    out="$( (ulimit -f "$lim"; node "$here/../standin/home-write.js") )"; c=$?
    [ -n "$out" ] && printf '%s\n' "$out" >> "$BB_LEDGER"
    [ "$c" = 0 ] || exit "$c"
    what=ok ;;
  # a match the runner is asked to stop (tests/stop.rs). Both stay busy (no stall) and leave a process of their own in
  # the lane's group, as a proxy is: `leave` exits on the runner's SIGINT without it, `deaf` ignores SIGINT, so only the
  # group's SIGKILL ends it. (A background job of a script ignores SIGINT.) `deaf`'s is a box, as a real lane's model
  # runs in one (its bwrap starts a session of its own inside; --die-with-parent ends it with the bwrap).
  leave|deaf)
    req
    if [ "$what" = deaf ]; then "$BB_BOX_EXE" box "$BB_SIDE" -- sleep 1000 & else sleep 1000 & fi
    if [ "$what" = deaf ]; then trap '' INT; else trap 'exit 0' INT; fi
    while :; do echo "standin lane: busy"; sleep 0.3; done ;;
  # the box goes over its disk cap at once, and then the lane's own write meets the full disk (ENOSPC, the host's
  # error as hostfile.js words it): with the side over its cap, the side's own failure, never a void (tests/match.rs)
  disk-infra)
    "$BB_BOX_EXE" box "$BB_SIDE" --ro-at "$here/box" /opt/lane --env "BB_DO=disk-burst" --env "BB_PHASE=$BB_PHASE" --env "BB_TURN=$BB_TURN" \
      -- /bin/bash /opt/lane/standin.sh < "$BB_PROMPT"
    led '{"type":"infra","what":"home/.claude/settings.json: ENOSPC: no space left on device, write (the host'"'"'s error)"}'
    exit 75 ;;
esac
req
if [ "$what" = money ]; then ( while :; do req; sleep 0.2; done ) & fi
"$BB_BOX_EXE" box "$BB_SIDE" --ro-at "$here/box" /opt/lane --env "BB_DO=$what" --env "BB_STANDIN_TARGET=${BB_STANDIN_TARGET:-}" --env "BB_PHASE=$BB_PHASE" \
  --env "BB_TURN=$BB_TURN" -- /bin/bash /opt/lane/standin.sh < "$BB_PROMPT" &
box=$!
trap 'kill -INT "$box" 2>/dev/null; wait "$box"; exit 0' INT
wait "$box"
