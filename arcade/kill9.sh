#!/bin/bash
# Twin (d): kill -9 recovery (NOT a power-loss test). Runs INSIDE a twin
# container; /out is a real mounted disk. The soak writes a DISC segment file;
# the process is killed with SIGKILL at a random moment; `soak verify` must then
# open the file (cutting a torn tail if the kill landed mid-write), replay it and
# check the whole chain. Repeats ROUNDS times.
# Limit: the kernel page cache survives a kill -9, so lost-fsync corruption is
# not covered. That needs the QEMU image with a block device (later).
set -u
exec 2>&1
rounds=${ROUNDS:-12}
D=/out/kill9
mkdir -p "$D"
bad=0
for i in $(seq 1 "$rounds"); do
  rm -rf "${D:?}/run"
  /opt/bin/soak run 600 "$D/run" "$i" >"$D/run.out" 2>&1 &
  pid=$!
  # 0.4 to 2.0 seconds: past start-up, inside the write loop.
  ms=$((RANDOM % 1601 + 400))
  sleep "$((ms / 1000)).$(printf %03d $((ms % 1000)))"
  kill -9 "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  out=$(/opt/bin/soak verify "$D/run/soak.seg" 2>&1)
  rc=$?
  echo "round $i: killed after ${ms} ms, verify rc=$rc: $out"
  [ "$rc" -eq 0 ] || bad=$((bad + 1))
done
echo "kill9: $rounds rounds, $bad failed verifications"
[ "$bad" -eq 0 ] || { echo "kill9: $bad failed verifications" >>/out/FAIL; exit 0; }
echo PASS
exit 0
