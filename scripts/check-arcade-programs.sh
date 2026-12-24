#!/bin/bash
# FT-46: the virtual ARCADE twins run the test executables in a slim Debian image.
# A test that runs a program the image does not have passes pull request CI (the
# GitHub runner has nearly everything) and only fails the next nightly run. This
# fails such a pull request instead.
#
# It reads the program names written out in Command::new("name") under
# crates/*/tests. It does not see a name held in a variable, a program a shell
# script or a Python program runs, or unit tests under src/.
# Usage: check-arcade-programs.sh [REPO_DIR]
set -euo pipefail
cd "${1:-$(dirname "$0")/..}"

# In the twin image: the first group is in debian:*-slim itself, the second is
# what arcade/Dockerfile installs (add the package there before the name here).
have=' bash sh sed id kill mkfifo tar sha256sum true '
have+='git jq python3 ssh ssh-keygen '

bad=0
while IFS=: read -r file line call; do
  name=${call#*\"}
  name=${name%\"*}
  case $name in /*) continue ;; esac # a full path: checked by whoever wrote it
  case $have in
    *" $name "*) ;;
    *)
      echo "$file:$line: runs '$name', which the virtual ARCADE twins do not have (arcade/Dockerfile, scripts/check-arcade-programs.sh)"
      bad=1
      ;;
  esac
done < <(grep -rnoE 'Command::new\("[^"]+"\)' crates/*/tests)
exit "$bad"
