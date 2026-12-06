#!/bin/bash
# Run one Kani harness in a throwaway package and judge the log.
# Usage: kani.sh PKG_DIR HARNESS TIMEOUT_SECONDS LOG_DIR
# Prints one markdown table row on stdout. Exit 0 when the harness is accepted,
# 1 when it is not (failed or vacuous), 2 when it timed out (row says "timed out"),
# 3 when the memory guard stopped it (row says "out of memory").
#
# Memory guard: CBMC on a big unwind can eat all the runner's RAM, and then the
# runner agent is killed ("runner has received a shutdown signal", exit 143) and
# the whole job is lost. So the run is started in its own process group and a
# watchdog polls MemAvailable; when it drops below KANI_MIN_AVAIL_MB (default
# 1200) the whole group is stopped cleanly, before the kernel or the runner
# reaps anything else, and the row says "out of memory (known limit)".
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
min_mb=${KANI_MIN_AVAIL_MB:-1200}
oomflag="$logs/.oom-${h//::/__}"
rm -f "$oomflag"
(cd "$pkg" && exec setsid timeout "$limit" cargo kani --harness "$h" --exact </dev/null >"$log" 2>&1) &
kpid=$!
(
  while kill -0 "$kpid" 2>/dev/null; do
    avail=$(awk '/^MemAvailable:/ {print int($2/1024)}' /proc/meminfo)
    if [ -n "$avail" ] && [ "$avail" -lt "$min_mb" ]; then
      echo "memory guard: ${avail} MB available < ${min_mb} MB, stopping $h" >> "$log"
      : > "$oomflag"
      # setsid made kpid a group leader (exec keeps the pid): stop the whole group.
      kill -TERM -- "-$kpid" 2>/dev/null || kill -TERM "$kpid" 2>/dev/null
      sleep 5
      kill -KILL -- "-$kpid" 2>/dev/null || true
      break
    fi
    sleep 2
  done
) &
wpid=$!
wait "$kpid"
rc=$?
kill "$wpid" 2>/dev/null; wait "$wpid" 2>/dev/null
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
# Only a run that did not exit cleanly can be an OOM stop: a harness that finished
# with exit 0 is judged on its log, even if the guard fired just as it ended.
if [ -e "$oomflag" ] && [ "$rc" -ne 0 ]; then
  echo "| $h | out of memory (known limit: stopped by the memory guard below ${min_mb} MB free) | $((e - s)) |"
  exit 3
fi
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
