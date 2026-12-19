#!/usr/bin/env bash
# The release check, in one command. Every step must pass:
#   1. the licence check (tests/licences.rs over `cargo metadata`) and the notices' crate list (release/notices.py)
#   2. the guest rebuilt byte for byte (sandbox/build.sh --check)
#   3. the public export of HEAD, scanned (release/export.sh into a temporary folder, removed after)
#   4. the whole test suite: every test binary `cargo test` would run, and the doc tests
# Cargo runs with -j 2 --release, tests under nice. The suite's test binaries run BB_CHECK_SLOTS at a time (default 3;
# 1 runs them one after another, as `cargo test` does), the slowest first by the last check's times. Each binary that
# plays matches still plays them one at a time. Usage: release/check.sh
set -uo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
fails=()
step() { echo; echo "== $1"; }
# cargo_test NAME GREP-PATTERN CARGO-ARGS...: runs cargo test, shows only the lines the pattern picks, and records NAME
# as failed when cargo itself fails (a failing test, an abort, a build error). The status is kept before the filter:
# `cargo | grep || true` followed by PIPESTATUS reads 0 whatever cargo did, because `|| true` resets it.
cargo_test() {
  local name="$1" pattern="$2" out st
  shift 2
  out="$(nice -n 19 cargo test -j 2 --release "$@" 2>&1)"; st=$?
  printf '%s\n' "$out" | grep -E "$pattern" || true
  if [ "$st" -ne 0 ]; then
    echo "$name: cargo exited with status $st; the last lines:"
    printf '%s\n' "$out" | tail -n 15
    fails+=("$name")
  fi
}
step "licence check"
cargo_test "licence check" "^test |test result|panicked|error|signal" --test licences
python3 -I release/notices.py --check || fails+=("notices")
step "guest rebuild (sandbox/build.sh --check)"
nice -n 19 sandbox/build.sh --check || fails+=("guest rebuild")
step "public export of HEAD and its scan"
[ -z "$(git status --porcelain --untracked-files=no)" ] || echo "note: the working tree has changes; the export is of HEAD"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bb-export.XXXXXX")"
release/export.sh "$tmp/tree" HEAD || fails+=("export scan")
rm -rf "${tmp:?}"
# suite: builds the test binaries, runs them $slots at a time and prints each one's result line with its name and time.
# A binary that fails (a failing test, an abort, a signal) is named in `fails` with the last lines of its output. The
# doc tests run after, through cargo. The times go to target/release-check-times.txt for the next check's order, and a
# failed binary's whole output to target/release-check-failed/.
suite() {
  local slots="${BB_CHECK_SLOTS:-3}" times="target/release-check-times.txt" dir list st name exe t t0 n=0 total=0 bad=()
  case "$slots" in '' | *[!0-9]* | 0) echo "BB_CHECK_SLOTS must be a whole number from 1"; fails+=("cargo test"); return ;; esac
  dir="$(mktemp -d "${TMPDIR:-/tmp}/bb-suite.XXXXXX")"
  rm -rf target/release-check-failed
  # one line per test binary: its name (lib, bin:NAME, or the test file's name) and its path
  list="$(nice -n 19 cargo test -j 2 --release --no-run --message-format=json-render-diagnostics 2>"$dir/build.txt" |
    python3 -I -c 'import json, sys
for l in sys.stdin:
    m = json.loads(l)
    if m.get("reason") == "compiler-artifact" and m["profile"]["test"] and m.get("executable"):
        k = m["target"]["kind"][0]
        print("lib" if k == "lib" else "bin:" + m["target"]["name"] if k == "bin" else m["target"]["name"], m["executable"])')"; st=$?
  if [ "$st" -ne 0 ] || [ -z "$list" ]; then
    echo "cargo test: the test binaries didn't build (status $st); the last lines:"
    tail -n 15 "$dir/build.txt"
    fails+=("cargo test")
    rm -rf "${dir:?}"
    return
  fi
  # the slowest first, by the last check's times (a binary with no time yet goes first)
  t0=$SECONDS
  while read -r name exe; do
    while [ "$(jobs -rp | wc -l)" -ge "$slots" ]; do wait -n; done
    (
      s=$SECONDS
      CARGO="$(command -v cargo)" CARGO_MANIFEST_DIR="$root" nice -n 19 "$exe" >"$dir/$name.out" 2>&1
      echo "$? $((SECONDS - s))" >"$dir/$name.status"
    ) &
  done < <(printf '%s\n' "$list" | while read -r name exe; do
    t="$(awk -v n="$name" '$1 == n { print $2; exit }' "$times" 2>/dev/null)"
    echo "${t:-999999} $name $exe"
  done | sort -k1,1nr | cut -d' ' -f2-)
  wait
  : >"$dir/times"
  while read -r name exe; do
    read -r st t <"$dir/$name.status" || { st=1; t=0; }
    echo "$name $t" >>"$dir/times"
    grep -E "^test result|FAILED|panicked|^error" "$dir/$name.out" | sed "s|\$| ($name, $t s)|"
    n=$((n + 1)); total=$((total + t))
    if [ "$st" -ne 0 ]; then
      [ "$st" -gt 128 ] && echo "$name: stopped by signal $((st - 128))"
      echo "$name: the test binary exited with status $st; the last lines (all of it: target/release-check-failed/$name.out):"
      tail -n 15 "$dir/$name.out"
      mkdir -p target/release-check-failed && cp "$dir/$name.out" target/release-check-failed/
      bad+=("$name")
    fi
  done < <(printf '%s\n' "$list" | sort)
  cp "$dir/times" "$times"
  echo "$n test binaries, $slots at a time: $((SECONDS - t0)) s ($total s one after another)"
  rm -rf "${dir:?}"
  cargo_test "doc tests" "^test result|FAILED|panicked|^error|signal" --doc
  [ ${#bad[@]} -eq 0 ] || fails+=("cargo test: ${bad[*]}")
}
step "cargo test"
suite
echo
if [ ${#fails[@]} -eq 0 ]; then echo "release check: all passed"; else echo "release check FAILED: ${fails[*]}"; exit 1; fi
