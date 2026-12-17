#!/usr/bin/env bash
# Runs the full test suite of a worktree on another machine (the spare mini), so the main machine's CPU stays free.
#
#   tools/remote-test.sh [WORKTREE] [-- EXTRA cargo test ARGS]
#
# It copies the worktree (tracked files and untracked ones that are not ignored, never target/) and the git history of
# its HEAD to ~/bb-remote/<worktree name>/ on the remote, runs `nice -n 19 cargo test -j 2 --release` there, prints the
# test summary and exits with cargo's own status (a failing test, a crash or a timeout is never a 0).
#
# The remote is `user@host` in $BB_REMOTE, or on the first line of ~/.config/battlebench/remote. It needs an ssh key
# (no password), rsync, git, node, python3, bwrap, a Rust toolchain on its PATH or in mise's shims, and a network for
# crates.io. Nothing is installed there: the crates cache (CARGO_HOME) and the build folders live under ~/<BB_REMOTE_DIR>/.
#
# Settings (environment): BB_REMOTE, BB_REMOTE_DIR (default bb-remote, relative to the
# remote home), BB_REMOTE_TIMEOUT (seconds, default 3600), BB_REMOTE_LOG (where the full output is kept locally, default
# <worktree>/out/remote-test.log).
set -uo pipefail

remote="${BB_REMOTE:-$(head -n1 "$HOME/.config/battlebench/remote" 2>/dev/null)}"
[ -n "$remote" ] || { echo "remote-test: set BB_REMOTE=user@host or put it on the first line of ~/.config/battlebench/remote" >&2; exit 2; }
rdir="${BB_REMOTE_DIR:-bb-remote}"
limit="${BB_REMOTE_TIMEOUT:-3600}"
ssh_opts=(-o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=30 -o ServerAliveCountMax=6)

wt=""
extra=()
while [ $# -gt 0 ]; do
  case "$1" in
    --) shift; extra=("$@"); break ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) [ -z "$wt" ] && wt="$1" || { echo "remote-test: unexpected argument: $1" >&2; exit 2; }; shift ;;
  esac
done
[ -n "$wt" ] || wt="$(cd "$(dirname "$0")/.." && pwd)"
wt="$(cd "$wt" 2>/dev/null && pwd)" || { echo "remote-test: no such folder" >&2; exit 2; }
[ -f "$wt/Cargo.toml" ] && git -C "$wt" rev-parse --git-dir >/dev/null 2>&1 || { echo "remote-test: $wt is not a Battle Bench worktree" >&2; exit 2; }

name="$(basename "$wt")"
case "$name" in *[!A-Za-z0-9._-]*|"") echo "remote-test: the folder name must be letters, digits, . _ -" >&2; exit 2 ;; esac
head="$(git -C "$wt" rev-parse --short HEAD)"
log="${BB_REMOTE_LOG:-$wt/out/remote-test.log}"
mkdir -p "$(dirname "$log")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bb-remote.XXXXXX")"
trap 'rm -rf "${tmp:?}"' EXIT

echo "remote-test: $name at $head -> $remote:~/$rdir/$name"
ssh "${ssh_opts[@]}" "$remote" "mkdir -p ~/'$rdir/$name/tree'" || { echo "remote-test: cannot reach $remote" >&2; exit 3; }

# 1. the git history of HEAD (a bundle, about 14 MB for the whole history), so the tests that need a git repository run
git -C "$wt" bundle create "$tmp/head.bundle" HEAD >/dev/null 2>&1 || { echo "remote-test: git bundle failed" >&2; exit 3; }
scp -q "${ssh_opts[@]}" "$tmp/head.bundle" "$remote:$rdir/$name/head.bundle" || { echo "remote-test: copy of the history failed" >&2; exit 3; }
ssh "${ssh_opts[@]}" "$remote" "cd ~/'$rdir/$name/tree' && { [ -d .git ] || git init -q; } && git fetch -q ../head.bundle HEAD && git checkout -q -f --detach FETCH_HEAD" \
  || { echo "remote-test: could not set up the repository on $remote" >&2; exit 3; }

# 2. the files of the working tree as they are now (uncommitted edits included), without target/ or .git
git -C "$wt" ls-files -z --cached --others --exclude-standard | grep -zv '^target/' > "$tmp/files"
# a file that git lists but that is deleted on disk is dropped
: > "$tmp/files.ok"
while IFS= read -r -d '' f; do [ -e "$wt/$f" ] || [ -L "$wt/$f" ] && printf '%s\0' "$f" >> "$tmp/files.ok"; done < "$tmp/files"
rsync -a --delete --delete-excluded --from0 --files-from="$tmp/files.ok" -e "ssh ${ssh_opts[*]}" "$wt/" "$remote:$rdir/$name/tree/" \
  --exclude=/.git --exclude=/target 2>&1 | tail -3
[ "${PIPESTATUS[0]}" -eq 0 ] || { echo "remote-test: the copy failed" >&2; exit 3; }

# 3. the run. The build folder lives beside the tree; a new one starts as a reflink copy of another's (instant, shares
# the dependency build), and cargo's lock keeps two runs of the same folder apart.
read -r -d '' script <<'REMOTE' || true
set -u
export PATH="$HOME/.local/share/mise/shims:$PATH"
cd ~/"$1/$2"
export CARGO_TARGET_DIR="$PWD/target" CARGO_HOME="$HOME/$1/cargo-home"
if [ ! -d target ]; then
  seed="$(ls -dt ~/"$1"/*/target 2>/dev/null | head -1)"
  [ -n "$seed" ] && cp -a --reflink=auto "$seed" target && echo "remote-test: build folder seeded from ${seed#$HOME/}"
fi
cd tree
rm -f ../test.log
start=$SECONDS
shift 3
# the licence tests run `cargo metadata --offline`, which wants the crates of every platform in Cargo.lock
nice -n 19 timeout "$LIMIT" cargo fetch --locked > ../test.log 2>&1 || echo "remote-test: cargo fetch failed (see the full log)"
nice -n 19 timeout "$LIMIT" cargo test -j 2 --release --color never --no-fail-fast "$@" >> ../test.log 2>&1
rc=$?
secs=$((SECONDS - start))
echo "== $(rustc -V), $(nproc) threads, load $(cut -d' ' -f1 /proc/loadavg), nice 19"
grep -E '^test result|^test .* (FAILED|failed)|panicked|^error|signal:|^failures:' ../test.log
awk '/^test result/ { p += $4; f += $6; i += $8 } END { printf "TOTAL: %d passed, %d failed, %d ignored\n", p, f, i }' ../test.log
echo "TIME: ${secs}s, cargo exit $rc"
exit $rc
REMOTE
ssh "${ssh_opts[@]}" "$remote" bash -s -- "$rdir" "$name" x "${extra[@]}" <<< "export LIMIT=$limit
$script" 2>&1 | tee "$log"
rc="${PIPESTATUS[0]}"
# pull the full output home for the notes
scp -q "${ssh_opts[@]}" "$remote:$rdir/$name/test.log" "${log%.log}-full.log" 2>/dev/null
echo "remote-test: exit $rc (summary in $log, full output in ${log%.log}-full.log)"
exit "$rc"
