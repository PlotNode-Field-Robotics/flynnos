#!/bin/bash
# Twin (c): memory pressure. A hog in the SAME container holds memory until only
# ~530 MB of the 2 GB cap is free, then the smoke cases run beside it. Fails if
# any case is OOM-killed, the hog dies, or a binary exceeds its RSS budget
# (checked by the driver from the .res files).
set -u
LIMIT_KB=$((2048 * 1024))
# Free must be more than one case may use (BUDGET_KB, 384 MB per process) and
# what it starts. With ~390 MB free there was no room (FT-46): flynnos-mcp's
# `it` alone holds about 200 MB since the server redacts with the scrubber, and
# each hub its tests have running about 50 MB more, several at a time.
FREE_KB=$((450 * 1024))
# 1 MB strings x 1500 ~ 1.5 GB held by awk, then it sleeps. The sleep must
# outlast the cases (they took about 120 s on one cpu, and a hog that had simply
# run out its sleep read as "hog was killed"); the script kills it at the end.
awk 'BEGIN{s="x"; for(k=0;k<20;k++) s=s s; for(i=0;i<1500;i++) a[i]=s i; system("sleep 3000")}' &
hog=$!
want=$(( (LIMIT_KB - FREE_KB) * 1024 - 100*1024*1024 ))
for _ in $(seq 1 100); do
  cur=$(cat /sys/fs/cgroup/memory.current)
  [ "$cur" -ge "$want" ] && break
  sleep 0.3
done
echo "pressure: container memory.current=$((cur / 1048576)) MB (cap 2048 MB) before cases"
[ "$cur" -ge "$want" ] || { echo "FAIL hog did not reach target"; echo "hog target missed" >>/out/FAIL; }
/twin/smoke.sh --no-cap-control
kill -0 "$hog" 2>/dev/null || { echo "FAIL hog was killed"; echo "hog killed" >>/out/FAIL; }
echo "pressure: after cases memory.current=$(( $(cat /sys/fs/cgroup/memory.current) / 1048576 )) MB"
# An unreadable measurement is a failure, never a pass: no file, no oom_kill
# line or a non-numeric value all fail.
events=/sys/fs/cgroup/memory.events
oom=$(awk '/^oom_kill /{print $2}' "$events" 2>/dev/null) || oom=''
echo "pressure: memory.events oom_kill=${oom:-UNREADABLE}"
case $oom in
  0) ;;
  ''|*[!0-9]*) echo "memory.events oom_kill unreadable" >>/out/FAIL ;;
  *) echo "oom_kill=$oom under pressure" >>/out/FAIL ;;
esac
kill "$hog" 2>/dev/null
exit 0
