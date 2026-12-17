#!/usr/bin/env bash
# Builds the v1 environment archive in two parts (design 7.2):
#   bb1-env-public.tar.zst   the public files of REV (release/public.txt): the engine, the guest, the pack, the
#                            prompts, the deals, the scoring code, the public house bots
#   bb1-env-private.tar.zst  the seed secret, the match sets and the gauntlet maps (from SETS), the house bots
#                            release/public.txt leaves out
# Each part holds its own SHA256SUMS; OUT/SHA256SUMS lists both archives, and its SHA-256 is the environment id.
# The archives are byte-for-byte repeatable: sorted names, owner 0, every mtime the commit's time, zstd -19 on one
# thread. The public part must pass the export scan, and no file may be in both parts.
# Usage: release/archive.sh OUT [--sets DIR] [--rev REV]      (SETS default: private/, as `battlebench mapset` wrote it)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="${1:?usage: release/archive.sh OUT [--sets DIR] [--rev REV]}"; shift
sets="$root/private"; rev=HEAD
while [ $# -gt 0 ]; do
  case "$1" in
    --sets) sets="$(cd "$2" && pwd)"; shift 2 ;;
    --rev) rev="$2"; shift 2 ;;
    *) echo "archive.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
mkdir -p "$out"; out="$(cd "$out" && pwd)"
case "$out/" in
  "$root/target/"*) ;;
  "$root/"*) echo "archive.sh: $out is inside the repository; choose a folder outside it" >&2; exit 2 ;;
esac
[ -z "$(ls -A "$out")" ] || { echo "archive.sh: $out is not empty" >&2; exit 2; }
[ -f "$sets/seed" ] && [ -d "$sets/maps" ] || { echo "archive.sh: $sets has no seed and maps/ (battlebench mapset)" >&2; exit 2; }
when="$(git -C "$root" log -1 --format=%ct "$rev")"
pub="$out/bb1-env-public"; priv="$out/bb1-env-private"
mkdir -p "$pub" "$priv"

# public: the export of REV, scanned
"$root/release/export.sh" "$pub" "$rev" > "$out/scan.txt" || { cat "$out/scan.txt" >&2; echo "archive.sh: the public part fails the scan" >&2; exit 1; }
tail -n 1 "$out/scan.txt"

# private: the sets as they are, and the house bots public.txt leaves out (at REV)
mkdir -p "$priv/private" "$priv/js/house"
cp "$sets/seed" "$priv/private/seed"
(cd "$sets" && find maps -type f -name '*.json' -print0 | sort -z | xargs -0 cp --parents -t "$priv/private")
python3 -I - "$root" "$rev" "$priv" <<'PY'
import os, subprocess, sys
root, rev, priv = sys.argv[1:]
sys.path.insert(0, os.path.join(root, "release"))
import public
pats = public.patterns("public.txt")
names = [f for f in public.head_files(rev) if f.startswith("js/house/") and f.endswith(".js") and f != "js/house/lib.js"]
for f in names:
    if not public.matches(f, pats):
        data = subprocess.run(["git", "-C", root, "show", f"{rev}:{f}"], check=True, capture_output=True).stdout
        open(os.path.join(priv, f), "wb").write(data)
PY
rmdir "$priv/js/house" "$priv/js" 2>/dev/null || true

# no file in both parts
both="$(comm -12 <(cd "$pub" && find . -type f | sort) <(cd "$priv" && find . -type f | sort))"
[ -z "$both" ] || { echo "archive.sh: in both parts: $both" >&2; exit 1; }

for part in "$pub" "$priv"; do
  (cd "$part" && find . -type f ! -name SHA256SUMS -printf '%P\0' | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS)
  name="$(basename "$part")"
  (cd "$out" && LC_ALL=C tar --sort=name --format=gnu --owner=0 --group=0 --numeric-owner --mtime="@$when" \
     --mode='u+rwX,go+rX,go-w' -cf - "$name" | zstd -q -19 -T1 -o "$name.tar.zst")
  echo "$name: $(wc -l < "$part/SHA256SUMS") files, $(du -sh "$out/$name.tar.zst" | cut -f1)"
done
(cd "$out" && sha256sum bb1-env-public.tar.zst bb1-env-private.tar.zst > SHA256SUMS)
echo "environment id (sha256 of SHA256SUMS): $(sha256sum "$out/SHA256SUMS" | cut -c1-64)"
