#!/usr/bin/env bash
# Build the workbench image (design 4.3): the model's whole world, as a file tree that the model's box mounts as its
# system (src/boxes.rs: the settings' `workbench`, default workbench/rootfs). Shell tools, git, ripgrep, jq, Python 3
# (standard library only), Node, and TypeScript when its package is given. No package manager, no compiler, no network
# tools: nothing can be installed. The `arena` and `budget` commands are not in the image: the box binds them.
# Copied from Screeps Bench's workbench/build.sh; its sim client is left out and Node comes from the official tarball.
#
# How: the tools are copied from this machine's Arch packages (the files `pacman -Ql` lists), with every shared library
# they load (ldd, to closure), and glibc's librt/libpthread/libdl/libm, which the Claude Code CLI loads. Node is the
# official linux-x64 tarball of NODE_VERSION, checked against its pinned sha256 (from nodejs.org's SHASUMS256.txt):
# the settings' workbench_sources.node_tarball when it names a copy, else downloaded from nodejs.org into .toolchain/.
# TypeScript is the npm package folder in workbench_sources.typescript (left out when null). The result is frozen by
# workbench/SHA256SUMS; VERSIONS.txt names every source and the versions as seen inside the box.
#
# Usage: workbench/build.sh      -> workbench/rootfs (git-ignored), workbench/SHA256SUMS, workbench/VERSIONS.txt
# Settings: BB_CONFIG, else battlebench.local.json, else config.example.json (the same order as the runner).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WB="$ROOT/workbench"
OUT="$WB/rootfs"
NODE_VERSION="v24.24.0"
NODE_TAR="node-$NODE_VERSION-linux-x64.tar.xz"
NODE_SHA256="e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17" # nodejs.org/dist/v24.24.0/SHASUMS256.txt

CFG="${BB_CONFIG:-}"
[ -n "$CFG" ] || { [ -f "$ROOT/battlebench.local.json" ] && CFG="$ROOT/battlebench.local.json"; } || CFG="$ROOT/config.example.json"
setting() { # a path setting: null -> empty; ~/ -> home; relative -> under the root
  local v; v="$(jq -r "$1 // empty" "$CFG")"
  case "$v" in "") ;; "~/"*) printf '%s\n' "$HOME/${v#\~/}" ;; /*) printf '%s\n' "$v" ;; *) printf '%s\n' "$ROOT/$v" ;; esac
}
NODE_SRC="$(setting '.workbench_sources.node_tarball')"
TS_SRC="$(setting '.workbench_sources.typescript')"
CLI="$(setting '.lanes["api-key/claude"].cli')"
[ -n "$CLI" ] || CLI="$(setting '.lanes["plan/claude"].cli')"

# Node: the pinned tarball, from the settings' copy or nodejs.org (the project's own server), checked by sha256.
if [ -z "$NODE_SRC" ]; then
  mkdir -p "$ROOT/.toolchain"
  NODE_SRC="$ROOT/.toolchain/$NODE_TAR"
  [ -f "$NODE_SRC" ] || curl -fsSL -o "$NODE_SRC" "https://nodejs.org/dist/$NODE_VERSION/$NODE_TAR"
fi
echo "$NODE_SHA256  $NODE_SRC" | sha256sum -c --quiet - || { echo "build.sh: $(basename "$NODE_SRC") is not the pinned $NODE_TAR" >&2; exit 1; }

rm -rf "${OUT:?}"
mkdir -p "$OUT"/usr/{bin,lib,local/bin,local/lib/node_modules,share} "$OUT"/etc

# Shell tools: every file these packages install under /usr/bin, plus their data that the tools need.
PKGS=(bash coreutils grep sed gawk findutils diffutils patch less which tar gzip xz ripgrep jq procps-ng file)
for p in "${PKGS[@]}"; do
  pacman -Qlq "$p" | grep -E '^/usr/bin/[^/]+$' | while read -r f; do cp -a "$f" "$OUT/usr/bin/"; done
done
mkdir -p "$OUT/usr/share/file" && cp -a /usr/share/file/misc "$OUT/usr/share/file/" 2>/dev/null || true # libmagic database for `file`
# git: the binary, its helpers and templates (the perl-based helpers won't run: there is no perl)
cp -a /usr/bin/git /usr/bin/git-shell "$OUT/usr/bin/"
cp -a /usr/lib/git-core "$OUT/usr/lib/"
mkdir -p "$OUT/usr/share/git-core" && cp -a /usr/share/git-core/templates "$OUT/usr/share/git-core/"
# Python 3: the interpreter and the standard library, without site-packages, tests, Tk, IDLE or pip's installer.
PY="$(readlink -f /usr/bin/python3)"; PYV="$(basename "$PY")"
cp -a "$PY" "$OUT/usr/bin/"; ln -sf "$PYV" "$OUT/usr/bin/python3"; ln -sf "$PYV" "$OUT/usr/bin/python"
mkdir -p "$OUT/usr/lib/$PYV"
( cd "/usr/lib/$PYV" && tar --exclude='./site-packages/*' --exclude='./test' --exclude='./idlelib' --exclude='./tkinter' \
    --exclude='./turtledemo' --exclude='./ensurepip' --exclude='./lib-dynload/_tkinter*' -cf - . ) | tar -xf - -C "$OUT/usr/lib/$PYV"
# Terminal descriptions for less and bash
for t in d/dumb l/linux v/vt100 x/xterm x/xterm-256color x/xterm-color s/screen s/screen-256color t/tmux t/tmux-256color; do
  [ -e "/usr/share/terminfo/$t" ] && { mkdir -p "$OUT/usr/share/terminfo/$(dirname "$t")"; cp -aL "/usr/share/terminfo/$t" "$OUT/usr/share/terminfo/$t"; }
done
# Node: bin/node from the tarball (its npm and corepack stay out: nothing can be installed)
tar -xJf "$NODE_SRC" -C "$OUT/usr/local/bin" --strip-components=2 "node-$NODE_VERSION-linux-x64/bin/node"

# Shared libraries, to closure. The loader itself first, and glibc's libraries the Claude Code CLI loads.
cp -aL /usr/lib/ld-linux-x86-64.so.2 "$OUT/usr/lib/"
for l in librt.so.1 libpthread.so.0 libdl.so.2 libm.so.6 libc.so.6; do cp -L "/usr/lib/$l" "$OUT/usr/lib/$l"; done
libs_of() { ldd "$1" 2>/dev/null | awk '/=> \//{print $3} /^\t\/usr\/lib/{print $1}'; }
declare -A SEEN=()
queue=()
while IFS= read -r -d '' f; do
  if head -c 4 "$f" 2>/dev/null | grep -q $'\x7fELF'; then queue+=("$f"); fi
done < <(find "$OUT/usr/bin" "$OUT/usr/local/bin" "$OUT/usr/lib/git-core" "$OUT/usr/lib/$PYV/lib-dynload" -type f -print0)
while [ ${#queue[@]} -gt 0 ]; do
  f="${queue[0]}"; queue=("${queue[@]:1}")
  for l in $(libs_of "$f"); do
    b="$(basename "$l")"
    [ -n "${SEEN[$b]:-}" ] && continue
    SEEN[$b]=1
    [ -e "$OUT/usr/lib/$b" ] || cp -L "$l" "$OUT/usr/lib/$b"
    queue+=("$OUT/usr/lib/$b")
  done
done

# TypeScript (an npm package folder, from the settings), for scripts a model writes in TypeScript.
TS_LINE="typescript: not in the image (workbench_sources.typescript is null)"
if [ -n "$TS_SRC" ]; then
  cp -a "$TS_SRC" "$OUT/usr/local/lib/node_modules/typescript"
  rm -rf "$OUT/usr/local/lib/node_modules/typescript/node_modules"
  cat > "$OUT/usr/local/bin/tsc" <<'X'
#!/bin/sh
exec /usr/local/bin/node /usr/local/lib/node_modules/typescript/bin/tsc "$@"
X
  chmod 755 "$OUT/usr/local/bin/tsc"
  TS_LINE="typescript: npm typescript $(jq -r .version "$TS_SRC/package.json"), files sha256 $( (cd "$OUT/usr/local/lib/node_modules/typescript" && find . -type f -print0 | sort -z | xargs -0 sha256sum) | sha256sum | cut -c1-16)"
fi
ln -sf bash "$OUT/usr/bin/sh"

# /etc: a user, a host name, git's identity. The uid is the builder's, because the box maps the caller's uid.
U="$(id -u)"; G="$(id -g)"
printf 'root:x:0:0::/root:/bin/bash\nmodel:x:%s:%s:model:/home/model:/bin/bash\nnobody:x:65534:65534::/:/usr/bin/nologin\n' "$U" "$G" > "$OUT/etc/passwd"
printf 'root:x:0:\nmodel:x:%s:\nnobody:x:65534:\n' "$G" > "$OUT/etc/group"
printf 'passwd: files\ngroup: files\nhosts: files\n' > "$OUT/etc/nsswitch.conf"
printf '127.0.0.1 localhost\n::1 localhost\n' > "$OUT/etc/hosts"
echo bench > "$OUT/etc/hostname"
printf '[user]\n\tname = model\n\temail = model@bench.invalid\n[init]\n\tdefaultBranch = main\n[safe]\n\tdirectory = *\n[advice]\n\tdetachedHead = false\n' > "$OUT/etc/gitconfig"
cat > "$OUT/etc/bash.bashrc" <<'X'
# The workbench shell (Battle Bench). The task is in /work/TASK.md; the tools in /work/TOOLS.md.
PS1='[bench \W]\$ '
X
cat > "$OUT/etc/profile" <<'X'
[ -f /etc/bash.bashrc ] && . /etc/bash.bashrc
X
find "$OUT" -exec touch -h -d '2026-12-16 00:00:00 UTC' {} +

# The image's checksums (files and symlinks), and the tools' versions as seen inside the model's box.
( cd "$OUT" && find . \( -type f -o -type l \) -print0 | sort -z | while IFS= read -r -d '' f; do
    if [ -L "$f" ]; then printf 'symlink  %s -> %s\n' "$f" "$(readlink "$f")"; else sha256sum "$f"; fi
  done ) > "$WB/SHA256SUMS"
{
  echo "# Workbench image, built $(date -u +%FT%TZ) by workbench/build.sh"
  echo "# id: sha256 of SHA256SUMS = $(sha256sum "$WB/SHA256SUMS" | cut -c1-16)"
  echo "# files: $(grep -c . "$WB/SHA256SUMS"), size: $(du -sh "$OUT" | cut -f1)"
  echo "# node: $NODE_TAR, sha256 $NODE_SHA256 (nodejs.org)"
  echo "# $TS_LINE"
  for p in "${PKGS[@]}" git python ncurses glibc; do pacman -Q "$p"; done | sed 's/^/# pacman: /'
} > "$WB/VERSIONS.txt"
BB="$ROOT/target/release/battlebench"
if [ -x "$BB" ] && [ -x "$ROOT/target/release/arena" ]; then
  # A side folder like the runner's, with this image as its system (src/boxes.rs)
  S="$ROOT/target/workbench-check"
  rm -rf "${S:?}"; mkdir -p "$S"/{home,work,arena}
  jq -n --arg s "$OUT" --arg e "$OUT/etc" --arg a "$ROOT/target/release/arena" '{system: $s, etc: $e, arena_bin: $a}' > "$S/box.json"
  "$BB" box "$S" -- /bin/bash -c '
    for c in "bash --version" "git --version" "rg --version" "jq --version" "python3 --version" "node --version" "tsc --version" "grep --version" "sed --version" "gawk --version" "find --version" "diff --version" "tar --version" "less --version" "file --version"; do
      command -v "${c%% *}" >/dev/null || { printf "%-20s %s\n" "${c%% *}" "(not in the image)"; continue; }
      printf "%-20s %s\n" "${c%% *}" "$($c 2>&1 | head -1)"; done
    printf "%-20s %s\n" curl "$(command -v curl || echo "(none: no network tools)")"
    printf "%-20s %s\n" pacman "$(command -v pacman || echo "(none: nothing can be installed)")"' >> "$WB/VERSIONS.txt"
  if [ -n "$CLI" ] && [ -f "$CLI" ]; then # the Claude Code CLI runs on the image alone (no host library bound in)
    printf '%-20s %s\n' claude "$("$BB" box "$S" --ro-at "$(dirname "$CLI")" /opt/claude -- /opt/claude/claude --version 2>&1 | head -1)" >> "$WB/VERSIONS.txt"
  fi
  rm -rf "${S:?}"
else
  echo "(the versions inside the box: build target/release/battlebench and arena first)" >> "$WB/VERSIONS.txt"
fi
cat "$WB/VERSIONS.txt"
