#!/bin/bash
# The live test of the macOS install (FT-821 M6), on a GitHub macos-15
# runner (a real Mac with passwordless sudo; never on Flynn's Macs), run by
# .github/workflows/mac-install.yml. It refuses to run anywhere else: it
# installs and purges the real launchd jobs.
#
#   bash .github/scripts/tentacle-macos-install.sh target/debug/tentacle
#
# Packs the built binary as a release tarball, runs dist/macos/install.sh
# with --tarball, then checks on the real launchd:
#  1. both jobs run, the Tentacle as _tentacle and Apple's `log` as root;
#     root writes only in root-owned folders (the file root:_tentacle 0640
#     in a root:_tentacle 0750 folder);
#  2. a restarted `log` appends: a marker written before the restart is
#     still there, before a line the new `log` wrote (O_APPEND);
#  3. how late `log stream` lines reach the file, and whether any arrive
#     cut (measured and printed; fails only past 60 s);
#  4. newsyslog's rotation (forced): .0 holds the old lines, a new file is
#     made with the right owner and mode, `log` is restarted into it, and
#     the Tentacle follows by inode (its cursor names the new file);
#  5. the file size backstop: a copy of the job with a 64 KiB limit dies
#     with SIGXFSZ, launchd starts a new one, the file stays under the limit;
#  6. a second install keeps the key and leaves the unchanged log job alone;
#  7. uninstall.sh --purge removes everything.
# Every wait has a wall-clock deadline. Synthetic data only.
set -euo pipefail

if [ "${GITHUB_ACTIONS:-}" != true ]; then
  echo "tentacle-macos-install.sh: only on a GitHub runner (it installs and purges the real Tentacle)" >&2
  exit 2
fi
bin=${1:?usage: tentacle-macos-install.sh PATH-TO-TENTACLE}
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
dist=$root/crates/tentacle/dist
v=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/crates/tentacle/Cargo.toml" | head -1)
t=aarch64-apple-darwin
w=${RUNNER_TEMP:-$(mktemp -d)}/m6
FILE=/var/db/tentacle-oslog/oslog.ndjson
JOB=org.flynnos.tentacle
OSLOG=org.flynnos.tentacle-oslog
TEST_JOB=org.flynnos.tentacle-oslog-test
TEST_DIR=/var/db/tentacle-ci
summary=${GITHUB_STEP_SUMMARY:-/dev/stdout}

fail() {
  echo "::error::$*"
  # Everything that says why: both jobs as launchd sees them, their error
  # files, the unified-log folder, and whether logger lines reached the
  # unified log at all.
  for l in "$OSLOG" "$JOB" "$TEST_JOB"; do
    echo "--- launchctl print system/$l"
    sudo launchctl print "system/$l" 2> /dev/null | head -60 || echo "(not loaded)"
  done
  echo "--- /var/log/org.flynnos.tentacle-oslog.err (tail)"
  sudo tail -20 /var/log/org.flynnos.tentacle-oslog.err 2> /dev/null || true
  echo "--- /var/log/org.flynnos.tentacle.err (tail)"
  sudo tail -20 /var/log/org.flynnos.tentacle.err 2> /dev/null || true
  echo "--- /var/db/tentacle-oslog"
  sudo ls -la /var/db/tentacle-oslog 2> /dev/null || true
  echo "--- $FILE (tail, cut to 300 bytes a line)"
  sudo tail -5 "$FILE" 2> /dev/null | cut -c1-300 || true
  echo "--- log processes"
  pgrep -lf /usr/bin/log || true
  echo "--- tentacle-ci lines in the unified log (last 3 minutes)"
  /usr/bin/log show --last 3m --style compact --predicate 'eventMessage CONTAINS "tentacle-ci"' 2> /dev/null | tail -10 || true
  exit 1
}

# probe_until SECONDS TAG: log "TAG <n>" lines (matching the fixed
# predicate) once a second until one shows up in the file, so a `log` that
# is still starting (it streams from "now") cannot miss the only probe.
# Sets PROBE (the line found), PROBES (how many were sent) and PROBE_MS
# (from the first send to the arrival).
probe_until() {
  local secs=$1 tag=$2 end start k=0 found
  # `log stream` writes JSON, which escapes the slash ("I\/O error"), so
  # look for the part of the tag after "I/O error " (FT-872: the old search
  # for the whole tag never matched, whatever the wait).
  local key=${tag#tentacle-ci I/O error }
  end=$((SECONDS + secs))
  start=$(perl -MTime::HiRes=time -e 'printf "%.0f", time * 1000')
  while :; do
    k=$((k + 1))
    logger -p user.error "$tag $k"
    for _ in 1 2 3 4; do
      sleep 0.25
      found=$(sudo grep -o "$key [0-9]*" "$FILE" 2> /dev/null | head -1 || true)
      [ -z "$found" ] || break 2
    done
    [ "$SECONDS" -lt "$end" ] || fail "timed out after ${secs}s: no '$tag' line reached $FILE ($k sent; $(sudo grep -c 'tentacle-ci' "$FILE" 2> /dev/null || true) tentacle-ci lines in it)"
  done
  PROBE=$found
  PROBES=$k
  PROBE_MS=$(($(perl -MTime::HiRes=time -e 'printf "%.0f", time * 1000') - start))
}

# wait_for SECONDS DESCRIPTION COMMAND...: run COMMAND every half second
# until it succeeds, or fail once SECONDS have passed.
wait_for() {
  local secs=$1 what=$2
  shift 2
  local end=$((SECONDS + secs))
  until "$@" > /dev/null 2>&1; do
    [ "$SECONDS" -lt "$end" ] || fail "timed out after ${secs}s: $what"
    sleep 0.5
  done
}

job_field() { # job_field LABEL FIELD: "pid", "state", "runs", ...
  sudo launchctl print "system/$1" 2> /dev/null | awk -v k="$2" '$1 == k && $2 == "=" { print $3; exit }'
}
running() { [ "$(job_field "$1" state)" = running ]; }
size() { sudo stat -f %z "$1"; }

# ---- the package, as the release workflow makes it ----
rm -rf "$w"
mkdir -p "$w/pkg/tentacle-$v-$t"
cp "$bin" "$w/pkg/tentacle-$v-$t/tentacle"
cp -R "$dist" "$w/pkg/tentacle-$v-$t/dist"
COPYFILE_DISABLE=1 tar -C "$w/pkg" -czf "$w/tentacle-$v-$t.tar.gz" "tentacle-$v-$t"
(cd "$w" && shasum -a 256 "tentacle-$v-$t.tar.gz" > SHA256SUMS)
sed 's/^device = "DV-0"$/device = "DV-1"/' "$dist/macos/tentacle.macos.toml" > "$w/tentacle.toml"
openssl rand -hex 32 > "$w/kora.pub" # a synthetic Kora key

# Runner prep only: the installer refuses a binary folder whose parents
# another user could change. If the runner image left /usr/local to its
# user, give it back to root here (a throwaway runner, never a real Mac).
for d in /usr/local /usr/local/libexec; do
  if [ -d "$d" ] && [ "$(stat -f %u "$d")" != 0 ]; then
    echo "::notice::runner prep: $d was not root's; chown root:wheel"
    sudo chown root:wheel "$d"
    sudo chmod go-w "$d"
  fi
done

install_it() {
  sudo bash "$dist/macos/install.sh" --config "$w/tentacle.toml" --kora-pub "$w/kora.pub" \
    --tarball "$w/tentacle-$v-$t.tar.gz" --sums "$w/SHA256SUMS" --attested-elsewhere
}

# ---- 1. install and run ----
install_it | tee "$w/install1.out"
fp1=$(awk '/^fingerprint / { print $2 }' "$w/install1.out")
[ -n "$fp1" ] || fail "install printed no key fingerprint"
wait_for 30 "the Tentacle job running" running "$JOB"
wait_for 30 "the log job running" running "$OSLOG"
tpid=$(job_field "$JOB" pid)
lpid=$(job_field "$OSLOG" pid)
[ "$(ps -o user= -p "$tpid" | tr -d ' ')" = _tentacle ] || fail "the Tentacle does not run as _tentacle"
[ "$(ps -o user= -p "$lpid" | tr -d ' ')" = root ] || fail "the log job does not run as root"
wait_for 30 "the unified-log file" sudo test -f "$FILE"
want() { # want PATH "OWNER GROUP MODE"
  local got
  got=$(sudo stat -f '%Su %Sg %Lp' "$1")
  [ "$got" = "$2" ] || fail "$1 is $got, want $2"
}
want "$FILE" "root _tentacle 640"
want /var/db/tentacle-oslog "root _tentacle 750"
want /var/db/tentacle "_tentacle _tentacle 700"
want /var/log/org.flynnos.tentacle.err "_tentacle _tentacle 640"
want /etc/newsyslog.d/org.flynnos.tentacle-oslog.conf "root wheel 644"
[ "$(sudo cat /var/db/tentacle-oslog/oslog.pid)" = "$lpid" ] || fail "the pid file does not name the log job"
# The root log job delivers at all (before any restart).
probe_until 120 "tentacle-ci I/O error first probe $RANDOM"
echo "the root log job's first line arrived after $PROBES probe(s), ${PROBE_MS} ms"
echo "1. both jobs run (Tentacle as _tentacle, log as root); root writes only in root-owned folders"

# ---- 2. a restarted log appends ----
# Lines with "I/O error" in them match the fixed predicate from any process.
echo '{"synthetic":"m6-append-marker"}' | sudo tee -a "$FILE" > /dev/null
sudo launchctl kickstart -k "system/$OSLOG"
wait_for 30 "a new log process" bash -c "[ \"\$(sudo launchctl print system/$OSLOG | awk '\$1 == \"pid\" { print \$3; exit }')\" != '$lpid' ]"
wait_for 15 "the new log job running" running "$OSLOG"
probe_until 120 "tentacle-ci I/O error append probe $RANDOM"
echo "the restarted log's first line arrived after $PROBES probe(s), ${PROBE_MS} ms"
m=$(sudo grep -n m6-append-marker "$FILE" | cut -d: -f1)
p=$(sudo grep -n "$PROBE" "$FILE" | head -1 | cut -d: -f1)
[ -n "$m" ] && [ "$m" -lt "$p" ] || fail "the marker was overwritten: the restarted log did not append"
echo "2. a restarted log appends (marker at line $m, new probe at line $p)"

# ---- 3. how late, and are lines cut ----
lat=()
for i in 1 2 3 4 5; do
  probe_until 60 "tentacle-ci I/O error latency probe $i $RANDOM"
  lat+=("${PROBE_MS}ms/${PROBES}")
done
# A complete line is JSON or log's "Filtering the log data" header.
cut_lines=$(sudo cat "$FILE" | grep -cvE '^(\{.*\}|Filtering the log data.*)$' || true)
{
  echo "### macOS install (FT-821 M6)"
  echo "- log stream to a file, time to arrive / probes sent: ${lat[*]} (one probe a second until one arrives)"
  echo "- lines not whole JSON (cut or other): $cut_lines"
} >> "$summary"
echo "3. latency (ms / probes sent) ${lat[*]}; $cut_lines lines not whole JSON"

# ---- 4. newsyslog's rotation, followed by inode ----
lpid=$(job_field "$OSLOG" pid)
sudo newsyslog -F -f /etc/newsyslog.d/org.flynnos.tentacle-oslog.conf
wait_for 30 "the rotated file" sudo test -f "$FILE.0"
wait_for 30 "a log restarted by newsyslog" bash -c "[ \"\$(sudo launchctl print system/$OSLOG | awk '\$1 == \"pid\" { print \$3; exit }')\" != '$lpid' ]"
wait_for 30 "the log job running again" running "$OSLOG"
sudo grep -q m6-append-marker "$FILE.0" || fail "the old lines are not in $FILE.0"
want "$FILE" "root _tentacle 640"
if sudo grep -q "turned over" "$FILE"; then fail "newsyslog wrote a line into the JSON file"; fi
probe_until 120 "tentacle-ci I/O error rotation probe $RANDOM"
new_ino=$(sudo stat -f %i "$FILE")
# The Tentacle moves to the new file after SETTLE (2 s) and saves it.
wait_for 60 "the Tentacle's cursor on the new file" \
  bash -c "sudo cat /var/db/tentacle/oslog.cursor | grep -q '^v1 $new_ino '"
echo "- newsyslog rotation: .0 kept, a new root:_tentacle 0640 file, log restarted, the Tentacle followed by inode" >> "$summary"
echo "4. newsyslog rotated, log restarted into the new file, the Tentacle followed (inode $new_ino)"

# ---- 5. the file size backstop (SIGXFSZ) ----
LIMIT=65536
sudo mkdir -p "$TEST_DIR"
sudo cp "/Library/LaunchDaemons/$OSLOG.plist" "$w/test.plist"
sudo chown "$(id -u)" "$w/test.plist"
plutil -replace Label -string "$TEST_JOB" "$w/test.plist"
plutil -replace SoftResourceLimits.FileSize -integer "$LIMIT" "$w/test.plist"
plutil -replace StandardErrorPath -string "$TEST_DIR/err" "$w/test.plist"
plutil -replace ProgramArguments.2 -string \
  "umask 027; exec /usr/bin/log stream --style ndjson --level default --predicate \"\$0\" >> $TEST_DIR/o.ndjson" \
  "$w/test.plist"
plutil -replace ThrottleInterval -integer 2 "$w/test.plist"
sudo install -o root -g wheel -m 0644 "$w/test.plist" "/Library/LaunchDaemons/$TEST_JOB.plist"
sudo launchctl bootstrap system "/Library/LaunchDaemons/$TEST_JOB.plist"
# The job may already have started and been stopped again (it is killed at
# the 64 KiB limit by design, and a loaded runner can be slow to show the
# brief "running" state): it has started once launchd counts a run.
started() { running "$1" || [ "$(job_field "$1" runs)" -ge 1 ] 2> /dev/null; }
wait_for 60 "the test log job running (or run once)" started "$TEST_JOB"
r1=$(job_field "$TEST_JOB" runs)
r1=${r1:-0}
sleep 2
fill() { # fill UNTIL-COMMAND...: log 2 KiB lines until the command succeeds (90 s)
  local pad end=$((SECONDS + 90)) i=0
  pad=$(printf 'x%.0s' $(seq 1 2000))
  until "$@" > /dev/null 2>&1; do
    [ "$SECONDS" -lt "$end" ] || fail "timed out filling: $*"
    i=$((i + 1))
    logger -p user.error "tentacle-ci I/O error fill $i $pad"
    sleep 0.05
  done
}
# The log job is stopped at the limit and launchd counts a new run.
fill bash -c "[ \"\$(sudo launchctl print system/$TEST_JOB | awk '\$1 == \"runs\" { print \$3; exit }')\" -gt '$r1' ]"
sudo launchctl print "system/$TEST_JOB" | grep -iE 'last exit|terminat|runs' || true
grep -qiE 'file size|signal = 25|SIGXFSZ' <<< "$(sudo launchctl print "system/$TEST_JOB")" \
  || echo "note: launchd did not name SIGXFSZ as the last exit (see above)"
sz=$(size "$TEST_DIR/o.ndjson")
[ "$sz" -le "$LIMIT" ] || fail "the file is $sz bytes, past the $LIMIT limit"
sudo launchctl bootout "system/$TEST_JOB" || true
sudo rm -rf "/Library/LaunchDaemons/$TEST_JOB.plist" "$TEST_DIR"
echo "- the size backstop: log exits at the limit and launchd restarts it; the file stayed at $sz bytes (limit $LIMIT)" >> "$summary"
echo "5. the size backstop stops log (new pid); the file stayed at $sz <= $LIMIT bytes"

# ---- 6. a second install (an upgrade) ----
install_it | tee "$w/install2.out"
grep -q "$OSLOG: unchanged, left running" "$w/install2.out" || fail "the second install reloaded the unchanged log job"
fp2=$(awk '/^fingerprint / { print $2 }' "$w/install2.out")
[ "$fp1" = "$fp2" ] || fail "the second install changed the device key"
wait_for 30 "the Tentacle running after the upgrade" running "$JOB"
sleep 15
running "$JOB" || fail "the Tentacle stopped after the upgrade"
echo "6. a second install keeps the key and leaves the log job alone"

# ---- 7. uninstall --purge ----
sudo bash "$dist/macos/uninstall.sh" --purge
for l in "$JOB" "$OSLOG"; do
  if sudo launchctl print "system/$l" > /dev/null 2>&1; then fail "$l still loaded"; fi
  [ ! -e "/Library/LaunchDaemons/$l.plist" ] || fail "$l.plist left behind"
done
[ ! -e /usr/local/libexec/flynnos/tentacle ] || fail "the binary is left behind"
for x in /var/db/tentacle /var/db/tentacle-oslog /etc/newsyslog.d/org.flynnos.tentacle-oslog.conf /var/log/org.flynnos.tentacle.err; do
  [ ! -e "$x" ] || fail "$x is left behind"
done
if dscl . -read /Users/_tentacle > /dev/null 2>&1; then fail "_tentacle is left behind"; fi
echo "7. uninstall --purge removed everything"
echo "macOS install live test: ok"
