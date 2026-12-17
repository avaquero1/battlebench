#!/usr/bin/env bash
# The release check, in one command. Every step must pass:
#   1. the licence check (tests/licences.rs over `cargo metadata`) and the notices' crate list (release/notices.py)
#   2. the guest rebuilt byte for byte (sandbox/build.sh --check)
#   3. the public export of HEAD, scanned (release/export.sh into a temporary folder, removed after)
#   4. the whole test suite (cargo test)
# Cargo runs with -j 2 --release, tests under nice. Usage: release/check.sh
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
step "cargo test"
cargo_test "cargo test" "^test result|FAILED|panicked|^error|signal"
echo
if [ ${#fails[@]} -eq 0 ]; then echo "release check: all passed"; else echo "release check FAILED: ${fails[*]}"; exit 1; fi
