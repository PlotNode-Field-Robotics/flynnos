#!/bin/bash
# The live test of the macOS install (FT-821 M6), on a GitHub macos-15
# runner (a real Mac with passwordless sudo; never on Flynn's Macs).
#
#   bash .github/scripts/tentacle-macos-install.sh target/debug/tentacle
#
# Packs the built binary as a release tarball, runs dist/macos/install.sh
# with --tarball, then checks on the real launchd:
#  1. both jobs run, the Tentacle as _tentacle and Apple's `log` as root,
#     and the unified-log file is root-owned 0644 in a _tentacle 0700 folder;
#  2. a restarted `log` appends: a marker written before the restart is
#     still there, before a line the new `log` wrote (O_APPEND);
#  3. how late `log stream` lines reach the file, and whether any arrive
#     cut (measured and printed; fails only past 60 s);
#  4. the file size limit: a copy of the job with a 64 KiB limit dies with
#     SIGXFSZ and launchd starts a new one; after a rename to .old, the old
#     `log` keeps writing .old only up to the limit, and the new one makes a
#     fresh file;
#  5. a second install keeps the key and leaves the unchanged log job alone;
#  6. uninstall.sh --purge removes everything.
# Every wait has a wall-clock deadline. Synthetic data only.
set -euo pipefail

bin=${1:?usage: tentacle-macos-install.sh PATH-TO-TENTACLE}
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
dist=$root/crates/tentacle/dist
v=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/crates/tentacle/Cargo.toml" | head -1)
t=aarch64-apple-darwin
w=${RUNNER_TEMP:-$(mktemp -d)}/m6
FILE=/var/db/tentacle/oslog.ndjson
JOB=org.flynnos.tentacle
OSLOG=org.flynnos.tentacle-oslog
TEST_JOB=org.flynnos.tentacle-oslog-test
TEST_DIR=/var/db/tentacle-ci
summary=${GITHUB_STEP_SUMMARY:-/dev/stdout}

fail() {
  echo "::error::$*"
  sudo launchctl print "system/$JOB" 2> /dev/null | head -40 || true
  sudo cat /var/log/tentacle/tentacle.err 2> /dev/null | tail -20 || true
  sudo cat /var/log/tentacle/oslog.err 2> /dev/null | tail -20 || true
  exit 1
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
[ "$(sudo stat -f '%Su %Lp' "$FILE")" = "root 644" ] || fail "$FILE is $(sudo stat -f '%Su %Lp' "$FILE"), want root 644"
[ "$(sudo stat -f '%Su %Lp' /var/db/tentacle)" = "_tentacle 700" ] || fail "/var/db/tentacle is not _tentacle 0700"
echo "1. both jobs run (Tentacle as _tentacle, log as root); file root 644 in a _tentacle 0700 folder"

# ---- 2. a restarted log appends ----
# Lines with "I/O error" in them match the fixed predicate from any process.
echo '{"synthetic":"m6-append-marker"}' | sudo tee -a "$FILE" > /dev/null
sudo launchctl kickstart -k "system/$OSLOG"
wait_for 30 "a new log process" bash -c "[ \"\$(sudo launchctl print system/$OSLOG | awk '\$1 == \"pid\" { print \$3; exit }')\" != '$lpid' ]"
wait_for 15 "the new log job running" running "$OSLOG"
sleep 2 # the new log stream starts at "now"
probe="tentacle-ci I/O error append probe $RANDOM"
logger -p user.error "$probe"
wait_for 60 "the probe after the restart" sudo grep -q "$probe" "$FILE"
m=$(sudo grep -n m6-append-marker "$FILE" | cut -d: -f1)
p=$(sudo grep -n "$probe" "$FILE" | head -1 | cut -d: -f1)
[ -n "$m" ] && [ "$m" -lt "$p" ] || fail "the marker was overwritten: the restarted log did not append"
echo "2. a restarted log appends (marker at line $m, new probe at line $p)"

# ---- 3. how late, and are lines cut ----
lat=()
for i in 1 2 3 4 5; do
  probe="tentacle-ci I/O error latency probe $i $RANDOM"
  start=$(perl -MTime::HiRes=time -e 'printf "%.0f", time * 1000')
  logger -p user.error "$probe"
  wait_for 60 "latency probe $i" sudo grep -q "$probe" "$FILE"
  end=$(perl -MTime::HiRes=time -e 'printf "%.0f", time * 1000')
  lat+=($((end - start)))
done
# A complete line is JSON or log's "Filtering the log data" header.
cut_lines=$(sudo cat "$FILE" | grep -cvE '^(\{.*\}|Filtering the log data.*)$' || true)
{
  echo "### macOS install (FT-821 M6)"
  echo "- log stream to a file: lines arrived after ${lat[*]} ms"
  echo "- lines not whole JSON (cut or other): $cut_lines"
} >> "$summary"
echo "3. latency ${lat[*]} ms; $cut_lines lines not whole JSON"

# ---- 4. the file size limit, SIGXFSZ, and .old ----
LIMIT=65536
sudo mkdir -p "$TEST_DIR"
sudo cp "/Library/LaunchDaemons/$OSLOG.plist" "$w/test.plist"
sudo chown "$(id -u)" "$w/test.plist"
plutil -replace Label -string "$TEST_JOB" "$w/test.plist"
plutil -replace SoftResourceLimits.FileSize -integer "$LIMIT" "$w/test.plist"
plutil -replace StandardErrorPath -string "$TEST_DIR/err" "$w/test.plist"
plutil -replace ProgramArguments.2 -string \
  "umask 022; exec /usr/bin/log stream --style ndjson --level default --predicate \"\$0\" >> $TEST_DIR/o.ndjson" \
  "$w/test.plist"
plutil -replace ThrottleInterval -integer 2 "$w/test.plist"
sudo install -o root -g wheel -m 0644 "$w/test.plist" "/Library/LaunchDaemons/$TEST_JOB.plist"
sudo launchctl bootstrap system "/Library/LaunchDaemons/$TEST_JOB.plist"
wait_for 30 "the test log job running" running "$TEST_JOB"
tp1=$(job_field "$TEST_JOB" pid)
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
# Half full, the Tentacle would rename it to .old: do that here.
fill bash -c "[ \$(sudo stat -f %z $TEST_DIR/o.ndjson) -gt $((LIMIT / 2)) ]"
sudo mv "$TEST_DIR/o.ndjson" "$TEST_DIR/o.ndjson.old"
# The old log keeps writing .old until the limit kills it; launchd then
# starts a new one, which makes a fresh o.ndjson.
fill bash -c "[ \"\$(sudo launchctl print system/$TEST_JOB | awk '\$1 == \"pid\" { print \$3; exit }')\" != '$tp1' ] && sudo test -f $TEST_DIR/o.ndjson"
sudo launchctl print "system/$TEST_JOB" | grep -iE 'last exit|terminat|runs' || true
old1=$(size "$TEST_DIR/o.ndjson.old")
[ "$old1" -le "$LIMIT" ] || fail ".old is $old1 bytes, past the $LIMIT limit"
grep -qiE 'file size|signal = 25|SIGXFSZ' <<< "$(sudo launchctl print "system/$TEST_JOB")" \
  || echo "note: launchd did not name SIGXFSZ as the last exit (see above)"
fill bash -c "[ \$(sudo stat -f %z $TEST_DIR/o.ndjson) -gt 8192 ]"
old2=$(size "$TEST_DIR/o.ndjson.old")
[ "$old1" = "$old2" ] || fail ".old still grew ($old1 to $old2) after its log exited"
sudo launchctl bootout "system/$TEST_JOB" || true
sudo rm -rf "/Library/LaunchDaemons/$TEST_JOB.plist" "$TEST_DIR"
echo "- at the file size limit log exits and launchd restarts it; .old stopped at $old1 bytes (limit $LIMIT)" >> "$summary"
echo "4. the limit stops log (new pid), .old stopped at $old1 <= $LIMIT bytes, a fresh file follows"

# ---- 5. a second install (an upgrade) ----
install_it | tee "$w/install2.out"
grep -q "$OSLOG: unchanged, left running" "$w/install2.out" || fail "the second install reloaded the unchanged log job"
fp2=$(awk '/^fingerprint / { print $2 }' "$w/install2.out")
[ "$fp1" = "$fp2" ] || fail "the second install changed the device key"
wait_for 30 "the Tentacle running after the upgrade" running "$JOB"
sleep 15
running "$JOB" || fail "the Tentacle stopped after the upgrade"
echo "5. a second install keeps the key and leaves the log job alone"

# ---- 6. uninstall --purge ----
sudo bash "$dist/macos/uninstall.sh" --purge
for l in "$JOB" "$OSLOG"; do
  if sudo launchctl print "system/$l" > /dev/null 2>&1; then fail "$l still loaded"; fi
  [ ! -e "/Library/LaunchDaemons/$l.plist" ] || fail "$l.plist left behind"
done
[ ! -e /usr/local/libexec/flynnos/tentacle ] || fail "the binary is left behind"
[ ! -e /var/db/tentacle ] || fail "/var/db/tentacle is left behind"
if dscl . -read /Users/_tentacle > /dev/null 2>&1; then fail "_tentacle is left behind"; fi
echo "6. uninstall --purge removed everything"
echo "macOS install live test: ok"
