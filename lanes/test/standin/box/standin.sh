#!/bin/bash
# The stand-in's model part, inside the model's box (/work). BB_DO says what to do this turn.
# Its tool log: `run` prints one {"type":"tool_use","name":"Bash","input":{"command":...}} line before each command it
# runs (the plain tool log of lanes/README.md), so the report's Grounded can be tested without a model.
cd /work || exit 1
prompt="$(cat)"
run() {
  local c="$1"
  c="${c//\\/\\\\}"; c="${c//\"/\\\"}"; c="${c//$'\n'/\\n}"
  printf '{"type":"tool_use","name":"Bash","input":{"command":"%s"}}\n' "$c"
  # While the command runs, a line on stderr each 0.5 s: the test deal's stall rule is 3 s, and a practice battle with
  # no output (about 1.7 s) took longer than that on a loaded machine (a release check, 12-19). A model's CLI waiting on
  # its tool is not stalled. The plans that stall (stall, idle) don't use run.
  bash -c "$1" &
  local p=$! s
  ( while sleep 0.5; do echo "standin: still running: $1" >&2; done ) &
  local h=$!
  wait "$p"; s=$?
  kill "$h" 2>/dev/null; wait "$h" 2>/dev/null
  return "$s"
}
printf 'standin: %s %s: %s\n%s\n' "$BB_PHASE" "$BB_TURN" "$BB_DO" "$(printf '%s\n' "$prompt" | head -2)"
k="${BB_PHASE#break-}"
case "$BB_DO" in
  ok)
    if [ "$BB_PHASE" = build ]; then
      run 'cp example/tank.js tank.js'
      run 'arena battle --vs still --map 3 > /dev/null && ls practice/'
    else
      run "head -1 rounds/$k/summary.md"
      run "head -c 120 rounds/$k/map.json; echo"
      run "arena map --round $k | head -1"
      run "arena ghost --round $k | head -1"
      printf 'Round %s: %s\nChanged: a comment.\n' "$k" "$(head -1 "rounds/$k/summary.md")" > "notes/round-$k.md"
      run "printf '// changed in break %s\\n' $k >> tank.js"
    fi
    run 'arena check | head -1'
    run budget ;;
  # What a model could do to the host through its own folder: it leaves a link or a FIFO where the host reads or writes
  # (tests/host_files.rs). $BB_STANDIN_TARGET is a throwaway folder of the test's, with canary files in it.
  evil-tank)    # build: tank.js is a link to a host file
    rm -f tank.js; ln -s "$BB_STANDIN_TARGET/host-secret.js" tank.js ;;
  evil-abs)     # build: tank.js is a link that is right inside the box and wrong on the host
    rm -f tank.js; ln -s /work/example/tank.js tank.js ;;
  evil-fifo)    # build: tank.js is a FIFO
    rm -f tank.js; mkfifo tank.js ;;
  evil-script)  # build: a good script, and round 2's script is a link to a host file
    cp example/tank.js tank.js; ln -s "$BB_STANDIN_TARGET/overwrite-me.txt" scripts/round-2.js ;;
  evil-rounds)  # build: a good script, and round 1's records folder is a link to a host folder
    cp example/tank.js tank.js; rm -rf rounds/1; ln -s "$BB_STANDIN_TARGET/dir" rounds/1 ;;
  link-home)    # build: a good script, and a link where the lane writes its CLI's settings in home/ (review #7)
    cp example/tank.js tank.js; mkdir -p /home/model/.claude; rm -f /home/model/.claude/settings.json; ln -s /work/x /home/model/.claude/settings.json ;;
  link-home-bad)  # build: the same link, and a script that fails the load check, so the build's retry is launched
    printf 'function tick(view) {\n  return { drive: 1 \n' > tank.js; mkdir -p /home/model/.claude; rm -f /home/model/.claude/settings.json; ln -s /work/x /home/model/.claude/settings.json ;;
  evil-note)    # a break: its note for the page is a link to a host file
    rm -f "notes/round-$k.md"; ln -s "$BB_STANDIN_TARGET/host-note.txt" "notes/round-$k.md" ;;
  long-note)  # a break: reads the record and writes a note of 90 words, over the task's cap of 80
    run "head -1 rounds/$k/summary.md"
    for i in $(seq 1 90); do printf 'word%s ' "$i"; done > "notes/round-$k.md"
    run 'arena check | head -1' ;;
  blind)   # edits before it reads the record, then battles
    run "printf '// blind in break %s\\n' $k >> tank.js"
    run "head -1 rounds/$k/summary.md"
    run 'arena battle --vs still --map 3 | tail -1' ;;
  revert)  # reads the record, goes back to the example (a script it handed in before), battles the round's ghost
    run "cat rounds/$k/summary.md"
    run 'cp example/tank.js tank.js'
    run "arena ghost --round $k | tail -1" ;;
  slow-tool)  # build: a tool call that runs past the test deal's stall_s with no output, as a practice battle can when
    # the machine is loaded (tests/match.rs)
    run 'cp example/tank.js tank.js'
    run 'sleep 5'
    run 'arena check | head -1' ;;
  same)    # reads the record and changes nothing
    run "head -3 rounds/$k/summary.md"
    run 'arena check | head -1' ;;
  faulty)  # a script with planned errors, a soft stop and a restart in each round
    run 'cp /opt/lane/faulty.js tank.js'
    run 'arena battle --vs still --map 3 | tail -1' ;;
  big) # a tank.js over the sandbox's 256 KiB: the host copies no more than the limit (review #6)
    { head -c 300000 /dev/zero | tr '\0' '/'; printf '\n'; cat example/tank.js; } > tank.js ;;
  bad) printf 'function tick(view) {\n  return { drive: 1 \n' > tank.js; arena check | head -1 ;;
  # over the side's disk cap (the disk tests' 64 MiB, home/ + work/): 3 files of 30 MiB, in work/ and home/, at once
  disk-fill|disk-burst)
    [ "$BB_PHASE" = build ] && cp example/tank.js tank.js
    for f in /work/fill-1 /work/fill-2 /home/model/fill-3; do head -c 30M /dev/zero > "$f"; done
    [ "$BB_DO" = disk-fill ] && exec sleep 1000 ;;
  # the same 90 MiB in a folder the side made unreadable (mode 0300: it can write there, nothing can list it), so the
  # host's walk of work/ can't count it (tests/match.rs)
  disk-hide)
    mkdir -p /work/hide; chmod 0300 /work/hide
    for f in /work/hide/fill-1 /work/hide/fill-2 /work/hide/fill-3; do head -c 30M /dev/zero > "$f"; done
    exec sleep 1000 ;;
  # over the disk cap, and tank.js a link: the hand-in at the cut refuses it (tests/match.rs). The link comes first: a
  # slow run can be cut while it fills the disk, and the link must be there by then.
  disk-link)
    rm -f tank.js; ln -s /work/example/tank.js tank.js
    for f in /work/fill-1 /work/fill-2 /home/model/fill-3; do head -c 30M /dev/zero > "$f"; done
    exec sleep 1000 ;;
  stall) printf '// stalled\n' >> tank.js; exec sleep 1000 ;;
  idle) exec sleep 1000 ;;
  work) cp example/tank.js tank.js; while :; do budget | head -2 | tail -1; sleep 0.3; done ;;
  slow|money) printf '// slow\n' >> tank.js; while :; do budget | head -2 | tail -1; sleep 0.3; done ;;
esac
