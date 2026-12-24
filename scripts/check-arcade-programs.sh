#!/bin/bash
# FT-46: the virtual ARCADE twins run the test executables in a slim Debian image.
# A test that runs a program the image does not have passes pull request CI (the
# GitHub runner has nearly everything) and only fails the next nightly run. This
# fails such a pull request instead.
#
# It reads the program names written out in Command::new("name") under
# crates/*/tests, comment lines aside. It does not see a name held in a variable,
# a program a shell script or a Python program runs, or unit tests under src/.
# Usage: check-arcade-programs.sh [REPO_DIR]
set -euo pipefail
cd "${1:-$(dirname "$0")/..}"

# In the twin image: first what debian:*-slim itself has, then what
# arcade/Dockerfile installs (add the package there before the name here).
have=' awk basename bash cat chmod cp cut date dd dirname env false find grep gzip '
have+='head id ln ls mkdir mkfifo mktemp mv readlink rm rmdir sed seq sh sha256sum '
have+='sleep sort stat tail tar tee test touch tr true uname wc xargs '
# git, jq, python3, openssh-client, procps (kill, pgrep, pkill, ps) and time
have+='git jq python3 ssh ssh-keygen kill pgrep pkill ps time '

# Taken first, so that a failed or empty search fails the check.
if ! found=$(grep -rnE 'Command::new\("[^"]+"\)' crates/*/tests); then
  echo "check-arcade-programs: the search of crates/*/tests failed or found no Command::new" >&2
  exit 1
fi

call='Command::new\("([^"]+)"\)(.*)'
comment='^[[:space:]]*//'
bad=0
while IFS=: read -r file line text; do
  [[ $text =~ $comment ]] && continue
  while [[ $text =~ $call ]]; do
    name=${BASH_REMATCH[1]}
    text=${BASH_REMATCH[2]}
    case $name in /*) continue ;; esac # a full path: checked by whoever wrote it
    case $have in
      *" $name "*) ;;
      *)
        echo "$file:$line: runs '$name', which the virtual ARCADE twins do not have (arcade/Dockerfile, scripts/check-arcade-programs.sh)"
        bad=1
        ;;
    esac
  done
done <<<"$found"
exit "$bad"
