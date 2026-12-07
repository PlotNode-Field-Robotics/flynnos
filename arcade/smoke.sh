#!/bin/bash
# Runs INSIDE a twin container. One case per workspace test executable, plus the
# cap control. Usage: smoke.sh [--no-cap-control]
# Inputs: /opt/bin (release/deps/ test executables, release/ binaries and soak). Results: /out/<case>.res
set -u
# Run each test from release/deps, as cargo does: tests locate sibling binaries
# (flynnos-mcp) by their own path. (/tmp/target/release is /opt/bin/release.)
for t in /tmp/target/release/deps/*; do
  n=$(basename "$t")
  # Tests write only to /tmp (a 256 MB tmpfs); the root is read-only.
  /twin/case.sh "test-$n" 0 "$t" </dev/null >"/tmp/test-$n.out" 2>"/tmp/test-$n.err"
  cp "/tmp/test-$n.out" "/tmp/test-$n.err" /out/ 2>/dev/null
done
if [ "${1:-}" != --no-cap-control ]; then
  # Control (oom_score_adj 1000 so the OOM killer picks this child, not the harness):
  # prove the 2 GB cap bites (a ~3 GB shell variable must be OOM-killed, rc 137).
  /twin/case.sh cap-control 137 bash -c 'echo 1000 >/proc/self/oom_score_adj; x=$(head -c 3000000000 /dev/zero | tr "\0" a); echo ${#x}' </dev/null >/tmp/cap.out 2>/tmp/cap.err
fi
exit 0
