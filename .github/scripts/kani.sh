#!/bin/bash
# Run one Kani harness in a throwaway package and judge the log.
# Usage: kani.sh PKG_DIR HARNESS TIMEOUT_SECONDS LOG_DIR
# Prints one markdown table row on stdout. Exit 0 when the harness is accepted,
# 1 when it is not (failed or vacuous), 2 when it timed out (row says "timed out").
#
# Vacuity guard: a harness is accepted only if its log shows
# `VERIFICATION:- SUCCESSFUL`, exactly one harness run, at least one SATISFIED
# cover, and no check whose status is anything but SUCCESS or SATISFIED (so no
# UNSATISFIABLE cover and no UNREACHABLE assertion in the harness file). An
# UNREACHABLE check inside the Rust toolchain's library or the proved crate's own
# source is normal (overflow guards that cannot happen; code after a refusal).
set -uo pipefail
pkg=$1 h=$2 limit=$3 logs=$4
mkdir -p "$logs"
log="$logs/${h//::/__}.log"
s=$(date +%s)
(cd "$pkg" && timeout "$limit" cargo kani --harness "$h" --exact </dev/null >"$log" 2>&1)
rc=$?
e=$(date +%s)
verdict=$(grep -E '^VERIFICATION:' "$log" | tail -1 || true)
badstat=$(awk '
  /^Check [0-9]+:/ { if (st != "") chk(); name = $0; st = ""; loc = ""; next }
  /- Status:/ { st = $NF; next }
  /- Location:/ { loc = $0; next }
  END { if (st != "") chk() }
  function chk() {
    if (st == "SUCCESS" || st == "SATISFIED") return
    if (st == "UNREACHABLE" && loc ~ /\/\.rustup\/toolchains\/|\/crates\/disc\/src\//) return
    print st " " name " " loc
  }' "$log" || true)
nsat=$(grep -cE 'Status: SATISFIED$' "$log" || true)
ok=1
[ "$rc" -eq 0 ] && [ "$verdict" = "VERIFICATION:- SUCCESSFUL" ] || ok=0
[ -z "$badstat" ] || ok=0
[ "${nsat:-0}" -ge 1 ] || ok=0
grep -qE 'Complete - 1 successfully verified harness(es)?, 0 failures, 1 total' "$log" || ok=0
if [ "$rc" -eq 124 ]; then
  echo "| $h | timed out after ${limit}s, covers satisfied: ${nsat:-0} | $((e - s)) |"
  exit 2
fi
note=""
[ "$ok" -eq 1 ] || note=" (not accepted)"
echo "| $h | ${verdict:-no verdict (rc $rc)}$note, covers satisfied: ${nsat:-0} | $((e - s)) |"
if [ "$ok" -ne 1 ]; then
  { echo '```'; echo "$badstat"; grep -E 'Failed Checks|unwinding assertion|FAILURE|UNSATISFIABLE|UNREACHABLE|error|Complete -' "$log" | head -12; echo '```'; } >&2
  exit 1
fi
