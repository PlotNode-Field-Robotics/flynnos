#!/usr/bin/env bash
# Tests for scripts/arcade-tv-update.sh (FT-773). adb and apksigner are fakes;
# the TVs are synthetic (tv-alpha ... on 127.0.0.2 ...); nothing leaves the
# machine. Needs Linux (all of 127.0.0.0/8 is loopback). Run from the repo root:
#   bash scripts/tests/arcade-tv-update-test.sh
set -uo pipefail
S=$PWD/scripts/arcade-tv-update.sh
w=$(mktemp -d)
lpid=""
trap 'rm -rf "$w"; [ -z "$lpid" ] || kill "$lpid" 2> /dev/null' EXIT
fail=0
no() { echo "FAIL: $*"; fail=1; }

mkdir -p "$w/stub" "$w/apk" "$w/state" "$w/tvs"
printf 'unsigned apk bytes\n' > "$w/apk/flynnos-tv-unsigned.apk"
printf '2500\n' > "$w/apk/version.txt"
printf 'synthetic keystore\n' > "$w/ks"
printf 'synthetic-password\n' > "$w/ks.pass"
printf 'synthetic-token\n' > "$w/gh-token"

# apksigner: copies the input to --out and logs its arguments
cat > "$w/stub/apksigner" << 'STUB'
#!/usr/bin/env bash
echo "apksigner $*" >> "$STUB_LOG"
while [ $# -gt 0 ]; do case "$1" in --out) out=$2; shift 2 ;; *) last=$1; shift ;; esac; done
cp "$last" "$out"
STUB
# adb: one folder per fake TV host in $TVDIR: `up` (reachable), `version` (the
# installed versionName), `refuse` (install fails), `started` (set when the
# listener is started; an install clears it, like a real install -r)
cat > "$w/stub/adb" << 'STUB'
#!/usr/bin/env bash
echo "adb $*" >> "$STUB_LOG"
# a real adb shell reads stdin: it must not be able to eat the TV list
cat > /dev/null
serial=""
if [ "$1" = "-s" ]; then serial=$2; shift 2; fi
host=${serial%%:*}
case "$1" in
  connect)
    h=${2%%:*}
    if [ -f "$TVDIR/$h/up" ]; then echo "connected to $2"; else echo "failed to connect to $2"; fi ;;
  shell)
    shift
    case "$*" in
      "dumpsys package com.flynnos.tv") v=$(cat "$TVDIR/$host/version" 2> /dev/null); [ -z "$v" ] || echo "    versionName=$v" ;;
      *start-foreground-service*) : > "$TVDIR/$host/started" ;;
    esac ;;
  install)
    if [ -f "$TVDIR/$host/refuse" ]; then echo "Failure [INSTALL_FAILED_VERSION_DOWNGRADE]"; exit 1; fi
    echo "0.1.2500" > "$TVDIR/$host/version"; rm -f "$TVDIR/$host/started"; echo Success ;;
esac
STUB
# gh: only `attestation verify` is used here; GH_FAIL=1 makes it refuse
cat > "$w/stub/gh" << 'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
[ "$1 $2" = "attestation verify" ] || exit 2
# the real gh needs the token to verify an attestation (FT-773 review)
[ -n "${GH_TOKEN:-}" ] || { echo "gh: no GH_TOKEN" >> "$STUB_LOG"; exit 4; }
[ "${GH_FAIL:-0}" != 1 ]
STUB
chmod +x "$w/stub/apksigner" "$w/stub/adb" "$w/stub/gh"

# a listener on every loopback address, standing in for the TV app's port
port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
python3 -c '
import socket, sys
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("0.0.0.0", int(sys.argv[1]))); s.listen(16)
while True: s.accept()' "$port" &
lpid=$!
sleep 1

export TVDIR=$w/tvs STUB_LOG=$w/calls
mk() { # host version [flags...]
  mkdir -p "$TVDIR/$1"
  [ -z "$2" ] || echo "$2" > "$TVDIR/$1/version"
  local h=$1; shift 2
  for f in "$@"; do : > "$TVDIR/$h/$f"; done
}
mk 127.0.0.2 0.1.2400 up               # tv-alpha: older, reachable: updated
mk 127.0.0.3 0.1.2500 up               # tv-bravo: same version: skipped
mk 127.0.0.4 0.1.2400                  # tv-charlie: unreachable: skipped
mk 127.0.0.5 0.1.2400 up refuse        # tv-delta: install refused: failed
mk 127.0.0.6 "" up                     # tv-echo: no TV app: skipped
mk 127.0.0.7 0.1.2600 up               # tv-foxtrot: newer than the build: skipped, not downgraded
mk 127.0.0.8 0.1.2400 up               # tv-juliet: listed after the bad lines: must still be updated
cat > "$w/tvs.list" << 'LIST'
# synthetic TVs
tv-alpha 127.0.0.2
tv-bravo 127.0.0.3:5556
tv-charlie 127.0.0.4
tv-delta 127.0.0.5
tv-echo 127.0.0.6
tv-foxtrot 127.0.0.7
tv-golf -127.0.0.9
-tv-hotel 127.0.0.9
tv-india 127.0.0.9;touch-x
tv-kilo 127.0.0.9:5x
tv-juliet 127.0.0.8
LIST
head -n 7 "$w/tvs.list" > "$w/good.list"

run() { # list file
  PATH="$w/stub:$PATH" ADB="$w/stub/adb" APKSIGNER="$w/stub/apksigner" GH="$w/stub/gh" STATE_DIR="$w/state" TV_LIST_FILE="$1" \
    TV_APK_DIR="$w/apk" TV_KEYSTORE="$w/ks" TV_KEYSTORE_PASS="$w/ks.pass" TV_KEY_ALIAS=synthetic \
    TV_GH_TOKEN_FILE="$w/gh-token" TV_LISTEN_PORT="$port" LISTEN_TRIES=2 LISTEN_WAIT=0 bash "$S"
}

: > "$STUB_LOG"
out=$(run "$w/tvs.list" 2>&1); rc=$?
echo "$out"

# newer installs, and the listener is restarted after the install
grep -q 'adb -s 127.0.0.2:5555 install -r' "$STUB_LOG" || no "the older TV was not updated"
[ -f "$TVDIR/127.0.0.2/started" ] || no "the listener was not restarted after the install"
grep -q 'updated: tv-alpha (0.1.2400 to 0.1.2500)' <<< "$out" || no "the update is not in the result"
# the same version skips: no install, no listener restart
grep -q 'tv-bravo (already 0.1.2500)' <<< "$out" || no "the same version was not skipped"
! grep -q 'adb -s 127.0.0.3:5556 install' "$STUB_LOG" || no "the same version was installed"
[ ! -f "$TVDIR/127.0.0.3/started" ] || no "the listener was restarted without an install"
# an unreachable TV is skipped, not failed, and nothing else is sent to it
grep -q 'tv-charlie (unreachable)' <<< "$out" || no "the unreachable TV was not skipped"
! grep -q 'adb -s 127.0.0.4' "$STUB_LOG" || no "commands went to an unreachable TV"
# no TV app: skipped; a refused install: failed and named
grep -q 'tv-echo (TV app not installed' <<< "$out" || no "a TV with no app was not skipped"
grep -q 'failed: tv-delta (install refused' <<< "$out" || no "a refused install was not failed"
[ "$rc" -ne 0 ] || no "a failed TV should make the run exit non-zero"
[ ! -f "$TVDIR/127.0.0.5/started" ] || no "the listener was started after a refused install"
# the list is read to the end although adb reads stdin: tv-juliet comes last
grep -q 'adb -s 127.0.0.8:5555 install -r' "$STUB_LOG" || no "the TV after the bad lines was not updated (adb ate the list?)"
grep -q 'updated: tv-alpha.*tv-juliet' <<< "$out" || no "alpha and juliet should both be updated"
# a TV already newer than the build is skipped, never downgraded
grep -q 'tv-foxtrot (newer than this build' <<< "$out" || no "a newer TV was not skipped"
! grep -q 'adb -s 127.0.0.7:5555 install' "$STUB_LOG" || no "a newer TV was downgraded"
# bad names and hosts are refused and never reach adb
grep -q 'refused: host starts with -' <<< "$out" || no "a host starting with - was not refused"
grep -q 'refused: name starts with -' <<< "$out" || no "a name starting with - was not refused"
grep -q 'refused: name or host has a character' <<< "$out" || no "a host with a bad character was not refused"
grep -q 'tv-kilo (refused: bad port)' <<< "$out" || no "a bad port was not refused"
! grep -q 'touch-x\|127.0.0.9' "$STUB_LOG" || no "a refused host reached adb"
# the build was verified (attestation) before it was signed
grep -q 'gh attestation verify .*flynnos-tv-unsigned.apk --repo .* --signer-workflow .*firetv.yml' "$STUB_LOG" || no "the APK's attestation was not verified"
# the token is still set when gh verifies (the fake gh fails without it), and
# is dropped only after the verify loop
! grep -q 'gh: no GH_TOKEN' "$STUB_LOG" || no "gh attestation verify ran without GH_TOKEN"
# reached: alpha, bravo, delta, echo, foxtrot, juliet (six); charlie was not
grep -q 'build 0.1.2500: reached 6, updated 2, skipped 4, failed 5' <<< "$out" || no "the result line is wrong"
[ -s "$w/state/tv-update.log" ] || no "no log line was written"
[ "$(grep -c 'install -r' "$STUB_LOG")" = 3 ] || no "only alpha, delta and juliet should be installed"
# the key is only named by file, and the password never appears
grep -q 'apksigner sign --ks .* --ks-pass file:' "$STUB_LOG" || no "the build was not signed with the keystore files"
! grep -q 'synthetic-password' "$STUB_LOG" "$w/state/tv-update.log" || no "the password reached a command or the log"

# a second run: everything is current, nothing is installed, exit 0
rm -f "$TVDIR/127.0.0.5/refuse" "$TVDIR/127.0.0.5/version"
echo 0.1.2500 > "$TVDIR/127.0.0.5/version"
: > "$STUB_LOG"
out=$(run "$w/good.list" 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a run with nothing to update should succeed"
! grep -q 'install -r' "$STUB_LOG" || no "a current TV was installed again"

# an attestation failure installs nothing: no signing, no adb at all
: > "$STUB_LOG"
mk 127.0.0.2 0.1.2400 up
out=$(GH_FAIL=1 run "$w/good.list" 2>&1); rc=$?
[ "$rc" -ne 0 ] || no "a failed attestation should fail the run"
grep -q 'attestation check failed' <<< "$out" || no "the attestation failure was not reported"
! grep -q '^adb \|^apksigner' "$STUB_LOG" || no "something was signed or sent to a TV after a failed attestation"
[ "$(cat "$TVDIR/127.0.0.2/version")" = 0.1.2400 ] || no "a TV changed after a failed attestation"

# a missing keystore stops the run before adb is touched
: > "$STUB_LOG"
out=$(PATH="$w/stub:$PATH" ADB="$w/stub/adb" STATE_DIR="$w/state" TV_LIST_FILE="$w/tvs.list" TV_APK_DIR="$w/apk" \
  TV_KEYSTORE="$w/none" TV_KEYSTORE_PASS="$w/ks.pass" bash "$S" 2>&1); rc=$?
{ [ "$rc" -ne 0 ] && [ ! -s "$STUB_LOG" ]; } || no "a missing keystore should stop the run before adb"

[ "$fail" = 0 ] && echo "arcade-tv-update tests passed"
exit "$fail"
