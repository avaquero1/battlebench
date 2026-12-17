#!/usr/bin/env bash
# Builds the public tree: the files of REV (default HEAD) that release/public.txt lists, copied into DEST, which must
# be empty or missing and outside the repository (target/ is allowed, for the tests). Then scans it.
# Usage: release/export.sh DEST [REV]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
dest="${1:?usage: release/export.sh DEST [REV]}"
rev="${2:-HEAD}"
mkdir -p "$dest"
dest="$(cd "$dest" && pwd)"
case "$dest/" in
  "$root/target/"*) ;;
  "$root/"*) echo "export.sh: $dest is inside the repository; choose a folder outside it" >&2; exit 2 ;;
esac
[ -z "$(ls -A "$dest")" ] || { echo "export.sh: $dest is not empty" >&2; exit 2; }
python3 -I "$root/release/public.py" list "$rev" > "$dest/.files"
n=$(wc -l < "$dest/.files")
(cd "$root" && tr '\n' '\0' < "$dest/.files" | xargs -0 git archive --format=tar "$rev" --) | tar -x -C "$dest"
rm "$dest/.files"
echo "export: $n files of $(git -C "$root" rev-parse --short "$rev") -> $dest"
python3 -I "$root/release/public.py" scan "$dest"
