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
step "licence check"
nice -n 19 cargo test -j 2 --release --test licences 2>&1 | grep -E "^test |test result|panicked|error" || true
[ "${PIPESTATUS[0]}" -eq 0 ] || fails+=("licence check")
python3 -I release/notices.py --check || fails+=("notices")
step "guest rebuild (sandbox/build.sh --check)"
nice -n 19 sandbox/build.sh --check || fails+=("guest rebuild")
step "public export of HEAD and its scan"
[ -z "$(git status --porcelain --untracked-files=no)" ] || echo "note: the working tree has changes; the export is of HEAD"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bb-export.XXXXXX")"
release/export.sh "$tmp/tree" HEAD | grep -v "^note (step N)" || fails+=("export scan")
rm -rf "${tmp:?}"
step "cargo test"
nice -n 19 cargo test -j 2 --release 2>&1 | grep -E "^test result|FAILED|panicked|^error" || true
[ "${PIPESTATUS[0]}" -eq 0 ] || fails+=("cargo test")
echo
if [ ${#fails[@]} -eq 0 ]; then echo "release check: all passed"; else echo "release check FAILED: ${fails[*]}"; exit 1; fi
