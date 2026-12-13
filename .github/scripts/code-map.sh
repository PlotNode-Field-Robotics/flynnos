#!/usr/bin/env bash
# Fails when CODEMAP.md names a file or folder that is not in the repository,
# or when CLAUDE.md no longer loads the map (FT-721). A path is anything in
# backticks with a slash and only path characters, so a top-level folder is
# written with its slash (`web/`). Commands, patterns and placeholders have
# other characters and are skipped.
set -euo pipefail
cd "$(dirname "$0")/../.."
bad=0
grep -qx '@CODEMAP.md' CLAUDE.md || { echo "CLAUDE.md has no line @CODEMAP.md"; bad=1; }
paths=$(grep -oE '`[A-Za-z0-9._/-]+`' CODEMAP.md | tr -d '`' | grep / | sort -u)
n=0
while IFS= read -r p; do
  n=$((n + 1))
  # tracked by git, so a leftover folder on this machine does not count
  if [ -z "$(git ls-files -- "$p" | head -n 1)" ]; then
    echo "CODEMAP.md names $p, which does not exist: fix the map"
    bad=1
  fi
done <<< "$paths"
echo "code map: $n paths checked"
exit "$bad"
