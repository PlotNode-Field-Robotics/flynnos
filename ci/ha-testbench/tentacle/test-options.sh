#!/usr/bin/env bash
# Runs run.sh's list-reading code (addons/tentacle/options.sh) against
# synthetic options files and checks the counts (FT-1134). Needs jq.
# Documentation addresses (192.0.2.0/24) only.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=../../../addons/tentacle/options.sh
. "$here/../../../addons/tentacle/options.sh"

d="$(mktemp -d)"
trap 'rm -rf "$d"' EXIT
printf '%s' '{"device_id":"DV-900","quiet_ssh_sources":["192.0.2.10","192.0.2.11"]}' >"$d/two.json"
printf '%s' '{"device_id":"DV-900","quiet_ssh_sources":[]}' >"$d/empty.json"
printf '%s' '{"device_id":"DV-900"}' >"$d/missing.json"

fail=0
check() { # name file want-count want-csv
  local csv n
  csv="$(quiet_ssh_sources_csv "$2")"
  n="$(quiet_ssh_count "$csv")"
  if [ "$n" = "$3" ] && [ "$csv" = "$4" ]; then
    echo "PASS $1: $n"
  else
    echo "FAIL $1: count $n (want $3)"
    fail=1
  fi
}
check "two addresses" "$d/two.json" 2 "192.0.2.10,192.0.2.11"
check "empty list" "$d/empty.json" 0 ""
check "missing key" "$d/missing.json" 0 ""
check "missing file" "$d/none.json" 0 ""

if quiet_ssh_sources_csv "$d/two.json" >/dev/null 2>&1 && printf '%s' '{bad' >"$d/bad.json" &&
  ! quiet_ssh_sources_csv "$d/bad.json" >/dev/null 2>&1; then
  echo "PASS unreadable JSON fails"
else
  echo "FAIL unreadable JSON must fail"
  fail=1
fi
exit "$fail"
