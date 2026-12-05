#!/bin/bash
# Twin (b): the soak and recovery drill inside the 2 GB cap, one case for the
# whole run. Env: SOAK_SECONDS (default 120).
set -u
secs=${SOAK_SECONDS:-120}
mkdir -p /tmp/soak
/twin/case.sh soak 0 /opt/bin/soak run "$secs" /tmp/soak 42 </dev/null >/tmp/soak.out 2>/tmp/soak.err
cp /tmp/soak.out /tmp/soak.err /out/ 2>/dev/null
cat /tmp/soak.out /tmp/soak.err
grep -q '^SOAK-RESULT ok' /tmp/soak.out || echo "soak did not report ok" >>/out/FAIL
exit 0
