#!/usr/bin/env bash
# Tests for the unattended mode of scripts/arcade-update.sh (AUTO=1): the
# guards that run before anything is installed, and whole updates (install,
# rollback, a run that is cut off) in a temporary folder. curl, gh, sudo,
# systemctl and date are stubs on PATH; nothing leaves the machine and nothing
# is installed on it. Needs Linux on aarch64 (the arcade-build runner). Run from the
# repo root:
#   bash scripts/tests/arcade-update-test.sh
set -uo pipefail
S=$PWD/scripts/arcade-update.sh
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
fail=0
no() { echo "FAIL: $*"; fail=1; }

mkdir -p "$w/stub" "$w/rel" "$w/state" "$w/bin" "$w/lib" "$w/web" "$w/creds"
# the release: SHA256SUMS naming one tarball (its bytes do not matter here)
sha=abc1234
printf 'not a real tarball\n' > "$w/rel/flynnos-aarch64-linux-$sha.tar.gz"
(cd "$w/rel" && sha256sum "flynnos-aarch64-linux-$sha.tar.gz" > SHA256SUMS)
printf '{"ok":true}' > "$w/rel/health"
printf '{}' > "$w/rel/build"
printf 'synthetic-test-token\n' > "$w/creds/gh-token"

# curl: serve files from $w/rel by name, log each one
cat > "$w/stub/curl" << 'EOF'
#!/usr/bin/env bash
out=""; url=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out=$2; shift 2 ;; -*) shift ;; *) url=$1; shift ;; esac
done
name=${url##*/}
echo "$name" >> "$STUB_LOG"
if [ -n "${CURL_RC:-}" ] && { [ -z "${CURL_ONLY:-}" ] || [ "$name" = "$CURL_ONLY" ]; }; then printf '%s' "${CURL_CODE:-000}"; exit "$CURL_RC"; fi
[ -f "$REL/$name" ] || exit 22
if [ -n "$out" ]; then cp "$REL/$name" "$out"; else cat "$REL/$name"; fi
EOF
# systemctl: flynnosd active or not (SVC_UP), sea-backup never
cat > "$w/stub/systemctl" << 'EOF'
#!/usr/bin/env bash
case "$*" in
  *sea-backup*) exit 3 ;;
  *is-active*) [ "${SVC_UP:-0}" = 1 ] ;;
  *MainPID*) if [ "${SVC_UP:-0}" = 1 ]; then echo 4242; else echo 0; fi ;;
  *) exit 1 ;;
esac
EOF
cat > "$w/stub/sudo" << 'EOF'
#!/usr/bin/env bash
# the running process is the installed file: /proc/<pid>/exe is the stub flynnosd
if [ "$1" = sha256sum ] && [ "${2#/proc/}" != "$2" ]; then shift; set -- sha256sum "$BIN_DIR/flynnosd"; fi
"$@"
EOF
cat > "$w/stub/gh" << 'EOF'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
EOF
# date: never inside the quiet window unless asked
cat > "$w/stub/date" << 'EOF'
#!/usr/bin/env bash
if [ "${1:-}" = +%H%M ]; then echo "${FAKE_HHMM:-1200}"; else exec /usr/bin/date "$@"; fi
EOF
printf '#!/usr/bin/env bash\nexit 0\n' > "$w/bin/flynnosd"
chmod +x "$w"/stub/* "$w/bin/flynnosd"

run() { # env for one AUTO=1 run; stdout is what the journal would get
  : > "$w/fetched"
  env PATH="$w/stub:$PATH" STUB_LOG="$w/fetched" REL="$w/rel" \
    STATE_DIR="$w/state" BIN_DIR="$w/bin" LIB_DIR="$w/lib" WEB_ROOT="$w/web" \
    CREDENTIALS_DIRECTORY="$w/creds" PORTAL_URL=https://portal.example.invalid AUTO=1 \
    "$@" bash "$S" > "$w/out" 2> "$w/err"
}
fetched() { grep -qx "$1" "$w/fetched"; }

# the attestation is never optional, and nothing forces
run REQUIRE_ATTESTATION=0 && no "AUTO=1 accepted REQUIRE_ATTESTATION=0"
grep -q 'always checks the attestation' "$w/err" || no "REQUIRE_ATTESTATION=0 refusal not said"
run FORCE=1 && no "AUTO=1 accepted FORCE=1"
# the Portal address is required and must be a plain https host
run PORTAL_URL= && no "AUTO=1 ran without PORTAL_URL"
for u in http://portal.example.invalid 'https://portal.example.invalid/x' 'https://a b' https://; do
  run PORTAL_URL="$u" && no "AUTO=1 accepted PORTAL_URL=$u"
done

# up to date: quiet, and only SHA256SUMS is fetched
echo "$sha 1700000000" > "$w/state/arcade-build"
run || no "up to date: exit $?"
[ ! -s "$w/out" ] || no "up to date wrote to the journal: $(cat "$w/out")"
fetched SHA256SUMS || no "up to date: SHA256SUMS not fetched"
fetched "flynnos-aarch64-linux-$sha.tar.gz" && no "up to date: the tarball was fetched"
grep -q '^gh ' "$w/fetched" && no "up to date: gh was run"

# a listed (failed) build: quiet, never fetched
echo "0000000 1600000000" > "$w/state/arcade-build"
echo "$sha 2026-01-01T00:00:00Z rolled back" > "$w/state/arcade-failed"
run || no "listed build: exit $?"
[ ! -s "$w/out" ] || no "listed build wrote to the journal: $(cat "$w/out")"
fetched "flynnos-aarch64-linux-$sha.tar.gz" && no "listed build: the tarball was fetched"
rm "$w/state/arcade-failed"

# the running install is unhealthy: said loudly, and the newer build is fetched
# and checked all the same (this one is not a real tarball, so it is refused)
run SVC_UP=0 && no "unhealthy: a broken tarball was accepted"
grep -q "^flynnos-update: WARNING: the running install is NOT HEALTHY .*$sha" "$w/out" || no "unhealthy: no warning line: $(cat "$w/out")"
fetched "flynnos-aarch64-linux-$sha.tar.gz" || no "unhealthy: the newer build was not fetched"
grep -q 'not healthy' "$w/state/arcade-update.log" || no "unhealthy: the run's log was not kept"
rm -f "$w/state/arcade-failed"

# the quiet window: one skip line, nothing fetched
run FAKE_HHMM=0317 || no "quiet window: exit $?"
grep -qx 'flynnos-update: skip: quiet window .*' "$w/out" || no "quiet window: no skip line"
[ ! -s "$w/fetched" ] || no "quiet window: something was fetched"

# another run holds the lock: one skip line, nothing fetched
flock "$w/state/arcade-update.lock" sleep 5 &
sleep 1
run || no "locked: exit $?"
grep -qx 'flynnos-update: skip: another update is running' "$w/out" || no "locked: no skip line: $(cat "$w/out")"
[ ! -s "$w/fetched" ] || no "locked: something was fetched"
wait

# no credential: fails with one line, nothing fetched
run CREDENTIALS_DIRECTORY="$w/none" && no "ran without the gh-token credential"
grep -q 'flynnos-update: failed: no gh-token credential' "$w/out" || no "no credential: no failed line: $(cat "$w/out")"

# by hand (AUTO=0) a bad checksum lists the build, and the timer then skips it quietly
(cd "$w/rel" && echo "0000000000000000000000000000000000000000000000000000000000000000  flynnos-aarch64-linux-$sha.tar.gz" > SHA256SUMS)
: > "$w/fetched"
env PATH="$w/stub:$PATH" STUB_LOG="$w/fetched" REL="$w/rel" STATE_DIR="$w/state" BIN_DIR="$w/bin" \
  LIB_DIR="$w/lib" WEB_ROOT="$w/web" bash "$S" > "$w/out" 2> "$w/err" && no "a bad checksum was accepted"
grep -q "^$sha .* checksum mismatch" "$w/state/arcade-failed" 2> /dev/null || no "a bad checksum was not listed"
run SVC_UP=1 || no "listed after a bad checksum: exit $?"
[ ! -s "$w/out" ] || no "listed after a bad checksum: wrote to the journal"

# network errors: exit 0 with one line, counted; the Nth in a row fails; a real
# HTTP error (403) fails at once; a good fetch resets the count
(cd "$w/rel" && sha256sum "flynnos-aarch64-linux-$sha.tar.gz" > SHA256SUMS)
echo "0000000 1600000000" > "$w/state/arcade-build"
rm -f "$w/state/arcade-netfail"
for i in 1 2 3 4 5; do
  run CURL_RC=35 NET_FAIL_MAX=6 || no "network down: run $i exit $?"
  grep -qx "flynnos-update: network unreachable (curl exit 35), will try next timer run ($i of 6 before an alert)" "$w/out" || no "network down: run $i line: $(cat "$w/out")"
done
run CURL_RC=35 NET_FAIL_MAX=6 && no "network down: the 6th run in a row did not fail"
grep -q 'flynnos-update: failed: network unreachable for 6 runs' "$w/out" || no "6th: no failed line: $(cat "$w/out")"
run CURL_RC=22 CURL_CODE=503 NET_FAIL_MAX=9 || no "HTTP 503: exit $?"
grep -q 'network unreachable (HTTP 503)' "$w/out" || no "HTTP 503 not treated as network"
run CURL_RC=22 CURL_CODE=403 && no "HTTP 403 did not fail"
grep -q 'flynnos-update: failed: download failed' "$w/out" || no "403: no failed line"

# FT-1870: a file that is gone (404) is publishing in progress: exit 0, and a
# failure only once that has lasted PUBLISH_WAIT with no good run between
tb="flynnos-aarch64-linux-$sha.tar.gz"
rm -f "$w/state/arcade-publishing" "$w/state/arcade-failed"
for f in SHA256SUMS "$tb"; do
  run SVC_UP=1 CURL_RC=22 CURL_CODE=404 CURL_ONLY="$f" || no "404 on $f: exit $? $(cat "$w/out" "$w/err")"
  grep -qx "flynnos-update: publishing in progress ($f is not in the release (HTTP 404)), will try next timer run" "$w/out" \
    || no "404 on $f: line: $(cat "$w/out")"
  [ -s "$w/state/arcade-publishing" ] || no "404 on $f: the start was not noted"
done
[ ! -e "$w/state/arcade-failed" ] || no "404: the build was listed"
[ ! -e "$w/state/arcade-netfail" ] || no "404: counted as a network failure"
# $1 = seconds since the first such result, $2 = since the last one
marker() { local t; t=$(date +%s); echo "$((t - $1)) $((t - $2))" > "$w/state/arcade-publishing"; }
gone() { run SVC_UP=1 CURL_RC=22 CURL_CODE=404 CURL_ONLY="$tb"; }
started_again() { # $1 = label: a plain wait, counted from now
  gone || no "$1: exit $? $(cat "$w/out")"
  grep -q 'publishing in progress' "$w/out" || no "$1: line: $(cat "$w/out")"
  read -r first _ < "$w/state/arcade-publishing"
  [ $(($(date +%s) - first)) -lt 60 ] || no "$1: the wait did not start again"
}
marker 840 60
gone || no "404 for 14 minutes: exit $?"
marker 960 60
gone && no "404 for 16 minutes did not fail"
grep -q '^flynnos-update: failed: publishing is stuck for 16 minutes: .*HTTP 404' "$w/out" || no "404 stuck: line: $(cat "$w/out")"
# told once: the runs after it say so and do not fail
gone || no "404 after it was told: exit $? $(cat "$w/out")"
grep -q 'publishing still stuck .*already reported' "$w/out" || no "404 after it was told: line: $(cat "$w/out")"
# a marker left from days ago, a clock that went back, a broken marker
marker 259200 259200
started_again "404 days after the last one"
marker -7200 -7200
started_again "404 after the clock went back"
echo 1700000000 > "$w/state/arcade-publishing"
started_again "404 with a marker of one number"
# a run that finds something else ends the wait, a failure too
marker 960 60
run SVC_UP=1 CURL_RC=22 CURL_CODE=403 && no "403 while waiting did not fail"
[ ! -e "$w/state/arcade-publishing" ] || no "a failed run did not end the publishing wait"
# the network says nothing about the release: the wait goes on
marker 600 60
run SVC_UP=1 CURL_RC=6 || no "network failure while waiting: exit $?"
[ -s "$w/state/arcade-publishing" ] || no "a network failure ended the publishing wait"
rm -f "$w/state/arcade-netfail"
echo "$sha 1700000000" > "$w/state/arcade-build"
run || no "404, then up to date: exit $?"
[ ! -e "$w/state/arcade-publishing" ] || no "a good run did not end the publishing wait"
echo "0000000 1600000000" > "$w/state/arcade-build"
# the tarball keeps failing while SHA256SUMS works: the count must still reach the alert
rm -f "$w/state/arcade-netfail" "$w/state/arcade-failed"
cp "$w/state/arcade-update.log" "$w/log.before"
for i in 1 2 3 4 5; do
  run SVC_UP=1 CURL_RC=35 CURL_ONLY="flynnos-aarch64-linux-$sha.tar.gz" NET_FAIL_MAX=6 || no "tarball down: run $i exit $?"
  grep -q "will try next timer run ($i of 6" "$w/out" || no "tarball down: run $i line: $(cat "$w/out") $(cat "$w/err")"
done
cmp -s "$w/log.before" "$w/state/arcade-update.log" || no "net-down runs overwrote the log"
run SVC_UP=1 CURL_RC=35 CURL_ONLY="flynnos-aarch64-linux-$sha.tar.gz" NET_FAIL_MAX=6 && no "tarball down: the 6th run did not fail"
echo "$sha 1700000000" > "$w/state/arcade-build"
run || no "recovery: exit $?"
[ ! -e "$w/state/arcade-netfail" ] || no "a good fetch did not reset the network failure count"

# the short name `gem` (link_gem is run by itself, under set -e, in an empty bin dir)
fn=$(sed -n '/^link_gem() {/,/^}$/p' "$S")
[ -n "$fn" ] || no "link_gem is gone from the script"
mkdir -p "$w/tools" "$w/rubybin" "$w/nogem"
for t in readlink rm ln mv; do ln -sf "$(command -v $t)" "$w/tools/$t"; done
printf '#!/bin/sh\n' > "$w/rubybin/gem"
chmod +x "$w/rubybin/gem"
try_link() { # env words (NAME=value) then nothing; BIN_DIR is $g; stderr to gem-err
  (
    set -euo pipefail
    BIN_DIR=$g
    GEM_OTHER_DIRS=$w/nogem
    PATH=$w/tools
    for kv in "$@"; do export "${kv?}"; done
    sudo() {
      if [ "${FAIL_CMD:-}" = "$1" ]; then return 1; fi
      "$@"
    }
    err() { echo "$*" >&2; }
    say() { echo "$*"; }
    eval "$fn"
    GEM_OTHER_DIRS=${GEM_OTHER_DIRS_T:-$GEM_OTHER_DIRS}
    PATH=${PATH_T:-$PATH}
    link_gem
  ) > "$w/gem-out" 2> "$w/gem-err"
}
fresh_bin() { rm -rf "$g"; mkdir -p "$g"; }
g=$w/gem-bin
fresh_bin
try_link || no "gem link: first run failed"
[ "$(readlink "$g/gem")" = flynnos ] || no "gem link: not a link to flynnos"
try_link || no "gem link: second run failed"
[ ! -s "$w/gem-err" ] || no "gem link: said something over its own link: $(cat "$w/gem-err")"
# another program in the way is never replaced
rm -f "$g/gem"
printf '#!/bin/sh\n' > "$g/gem"
try_link || no "gem link: refusal was an error"
[ -f "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: replaced another program"
grep -q 'another program' "$w/gem-err" || no "gem link: no note over another program"
# a real gem elsewhere (RubyGems): not linked, and our own link goes away when one appears
fresh_bin
try_link GEM_OTHER_DIRS_T="$w/rubybin" || no "gem link: other gem was an error"
[ ! -e "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: hid another gem in the usual directories"
grep -q 'another gem' "$w/gem-err" || no "gem link: no note for another gem"
fresh_bin
try_link PATH_T="$w/rubybin" || no "gem link: gem on the path was an error"
[ ! -e "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: hid a gem found by command -v"
fresh_bin
try_link || no "gem link: setup"
try_link GEM_OTHER_DIRS_T="$w/rubybin" || no "gem link: removal was an error"
[ ! -e "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: our link stayed over a real gem"
grep -q 'taken away' "$w/gem-err" || no "gem link: no note when our link was taken away"
# a foreign gem file is not ours to remove, even when a real gem exists
printf '#!/bin/sh\n' > "$g/gem"
try_link GEM_OTHER_DIRS_T="$w/rubybin" || no "gem link: foreign file case failed"
[ -f "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: removed a file that was not our link"
# failures are only notes: the step still ends well (it runs under set -e)
for cmd in ln mv; do
  fresh_bin
  try_link FAIL_CMD=$cmd || no "gem link: a failing $cmd stopped the step"
  [ ! -e "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: made a link though $cmd failed"
  [ ! -e "$g/.gem.new" ] && [ ! -L "$g/.gem.new" ] || no "gem link: left .gem.new after $cmd failed"
  grep -q 'could not link' "$w/gem-err" || no "gem link: no note after $cmd failed"
done
fresh_bin
mkdir -p "$g/.gem.new"
touch "$g/.gem.new/x"
try_link || no "gem link: a directory in the way stopped the step"
[ -d "$g/.gem.new" ] && [ ! -e "$g/gem" ] && [ ! -L "$g/gem" ] || no "gem link: touched a directory in the way"
grep -q 'in the way' "$w/gem-err" || no "gem link: no note for the directory in the way"

# --- whole updates -------------------------------------------------------
# A small box: "flynnosd" is a script whose version and health are in its text,
# "running" is the copy that the systemctl stub makes at a restart. The script
# under test is the real one with only the libpdfium pin swapped for a made-up file.
x=$w/box
mkdir -p "$x/stub" "$x/pkg"
cp "$w/stub/gh" "$w/stub/date" "$x/stub/"
echo "made-up library" > "$x/pkg/libpdfium.so"
pin=$(sha256sum "$x/pkg/libpdfium.so" | cut -d' ' -f1)
sed "s/^PDFIUM_SO_SHA256=.*/PDFIUM_SO_SHA256=$pin/" "$S" > "$x/update.sh"
grep -q "^PDFIUM_SO_SHA256=$pin\$" "$x/update.sh" || no "box: the libpdfium pin was not swapped"
all_bins="flynnosd flynnos-mcp flynnos-preview flynnos-previewd flynnos-copy flynnos-periscope flynnos-resolver flynnos tentacle-fleet"

cat > "$x/stub/curl" << 'EOF'
#!/usr/bin/env bash
out=""; url=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out=$2; shift 2 ;; -*) shift ;; *) url=$1; shift ;; esac
done
name=${url##*/}
echo "$name" >> "$STUB_LOG"
case "$url" in
  https://portal.example.invalid/*)
    [ ! -e "$BOX/caddy-down" ] || exit 7
    # a blip: as many requests fail as $BOX/blip holds
    n=$(cat "$BOX/blip" 2> /dev/null || echo 0)
    if [ "$n" -gt 0 ]; then echo "$((n - 1))" > "$BOX/blip"; exit 7; fi
    case "$name" in
      health) echo '{"ok":true}' ;;
      build) printf '{"server":"%s","web":"%s"}\n' "$("$BOX/running" version)" "$(basename "$(readlink "$WEB_ROOT/current")")" ;;
      build.json) if [ -n "${BAD_WEB:-}" ] && [[ $(readlink "$WEB_ROOT/current") = *bbbbbbb* ]]; then exit 7; fi; cat "$WEB_ROOT/current/build.json" ;;
    esac ;;
  *)
    [ -f "$BOX/rel/$name" ] || { printf 404; exit 22; }
    cp "$BOX/rel/$name" "$out" ;;
esac
EOF
# KILL_AT_RESTART: the updater gets this signal as the restart begins; a build
# whose text says HANG never gets ready. CADDY_DIES: Caddy goes down at the restart
cat > "$x/stub/systemctl" << 'EOF'
#!/usr/bin/env bash
echo "systemctl $*" >> "$STUB_LOG"
case "$*" in
  *sea-backup*) exit 3 ;;
  "is-active --quiet flynnosd") "$BOX/running" health ;;
  "is-active flynnosd") if [ -e "$BOX/stopped" ]; then echo inactive; elif "$BOX/running" health; then echo active; else echo failed; fi ;;
  *MainPID*) echo 4242 ;;
  *InvocationID*) cat "$BOX/invocation" 2> /dev/null || echo 0 ;;
  "restart flynnosd")
    if [ -n "${KILL_AT_RESTART:-}" ]; then kill "-$KILL_AT_RESTART" "$(cat "$BOX/pid")"; exit 1; fi
    cp "$BIN_DIR/flynnosd" "$BOX/running.new" && mv "$BOX/running.new" "$BOX/running"
    [ -z "${FILLS_DISK:-}" ] || touch "$BOX/full"
    [ -z "${MCP_COLD:-}" ] || touch "$BOX/cold"
    [ -z "${CADDY_DIES:-}" ] || touch "$BOX/caddy-down"
    echo "$(($(cat "$BOX/invocation" 2> /dev/null || echo 0) + 1))" > "$BOX/invocation"
    # CADDY_BLIPS: once, at the first restart
    if [ -n "${CADDY_BLIPS:-}" ] && [ ! -e "$BOX/blip" ]; then echo "$CADDY_BLIPS" > "$BOX/blip"; fi
    # CADDY_BACK: a Portal that was down answers again from the restart on
    [ -z "${CADDY_BACK:-}" ] || rm -f "$BOX/caddy-down"
    # BREAKS: from here on no build is healthy
    [ -z "${BREAKS:-}" ] || touch "$BOX/broken"
    ! grep -q HANG "$BOX/running" || exec /usr/bin/sleep 60
    "$BOX/running" health ;;
  "reset-failed flynnosd") ;;
  # side units: the ones named in $BOX/sides are installed and run. SIDE_DIES
  # names one that the new build leaves dead until it is restarted
  "is-active --quiet flynnos-"*.service | "is-active flynnos-"*.service | "cat flynnos-"*.service | \
    "try-restart flynnos-"*.service | "restart flynnos-"*.service | "reset-failed flynnos-"*.service)
    u="$*"
    u=${u##* }
    u=${u%.service}
    grep -qx "$u" "$BOX/sides" 2> /dev/null || exit 1
    case "$1" in
      try-restart) [ "$u" != "${SIDE_DIES:-}" ] || ! grep -q '^# 2' "$BIN_DIR/flynnos-mcp" || touch "$BOX/dead-$u" ;;
      restart) rm -f "$BOX/dead-$u" ;;
      is-active)
        if [ -e "$BOX/dead-$u" ]; then
          [ "$2" = --quiet ] || echo failed
          exit 3
        fi
        [ "$2" = --quiet ] || echo active ;;
    esac ;;
  *) exit 1 ;;
esac
EOF
# FAIL: a command that matches this pattern fails
cat > "$x/stub/sudo" << 'EOF'
#!/usr/bin/env bash
# shellcheck disable=SC2254
case "$*" in ${FAIL:-none}) exit 1 ;; esac
case "$1" in
  sync | chown) exit 0 ;;
  sha256sum) case "$2" in /proc/*) exec sha256sum "$BOX/running" ;; esac ;;
  install) # nobody is root here
    a=()
    while [ $# -gt 0 ]; do case "$1" in -o | -g) shift 2 ;; *) a+=("$1"); shift ;; esac; done
    set -- "${a[@]}" ;;
esac
exec "$@"
EOF
cat > "$x/stub/stat" << 'EOF'
#!/usr/bin/env bash
if [ "$2" = %u ]; then echo 0; else echo 755; fi
EOF
# DIES_IN_WAIT: the daemon turns unhealthy while the Portal is asked again (the
# Portal stub still hears its version)
cat > "$x/stub/sleep" << 'EOF'
#!/usr/bin/env bash
if [ "$1" = 10 ] && [ -n "${DIES_IN_WAIT:-}" ]; then printf '#!/bin/sh\n[ "$1" != version ] || { echo "flynnosd 2"; exit 0; }\nexit 1\n' > "$BOX/running"; fi
EOF
# the MCP door: runs the command as given (nobody is flynnos here)
cat > "$x/stub/systemd-run" << 'EOF'
#!/usr/bin/env bash
while [ "${1#-}" != "$1" ]; do if [ "$1" = -p ]; then shift; fi; shift; done
echo "mcp-door $*" >> "$STUB_LOG"
[ -z "${NO_DOOR:-}" ] || exit 1
exec "$@"
EOF
# gh: ATTEST_ERR is what `attestation verify` says when it fails
cat > "$x/stub/gh" << 'EOF'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
if [ -n "${ATTEST_ERR:-}" ] && [ "$1 $2" = "attestation verify" ] && [ "$3" != --help ]; then
  echo "Error: $ATTEST_ERR" >&2
  exit 1
fi
EOF
# journalctl: what the previous flynnosd logged at its start ($BOX/journal)
cat > "$x/stub/journalctl" << 'EOF'
#!/usr/bin/env bash
echo "journalctl $*" >> "$STUB_LOG"
cat "$BOX/journal" 2> /dev/null
EOF
chmod +x "$x"/stub/*

# flynnos-mcp of a version: ok answers; dead says nothing; noread fails the read;
# flaky says nothing for as many sessions as $BOX/flaky holds. While $BOX/cold
# is there (MCP_COLD: from a restart on) none of them says anything
mcp() { # $1 = version, $2 = ok, dead or noread
  printf '#!/usr/bin/env bash\n# %s\n' "$1"
  # shellcheck disable=SC2016
  echo '[ "${1:-}" != --help ] || exit 0'
  [ "$2" != dead ] || { echo 'exit 1'; return; }
  echo "kind=$2"
  cat << 'EOF'
[ ! -e "$BOX/cold" ] || exit 1
if [ "$kind" = flaky ]; then
  n=$(cat "$BOX/flaky" 2> /dev/null || echo 0)
  if [ "$n" -gt 0 ]; then echo "$((n - 1))" > "$BOX/flaky"; exit 1; fi
fi
while IFS= read -r l; do
  case "$l" in
    *'"method":"initialize"'*) echo '{"jsonrpc":"2.0","id":1,"result":{}}' ;;
    *tools/list*) echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"get"}]}}' ;;
    *tools/call*)
      if [ "$kind" = noread ]; then echo '{"jsonrpc":"2.0","id":3,"result":{"isError":true}}'
      else echo '{"jsonrpc":"2.0","id":3,"result":{"content":[]}}'; fi ;;
  esac
done
EOF
}

daemon() { # $1 = version, $2 = ok, sick, readonly or HANG
  local rc=0 state=ok
  [ "$2" = ok ] || rc=1
  # readonly: answers, but takes no writes, so status fails with 4 (FT-1779)
  [ "$2" != readonly ] || { rc=0; state=read_only; }
  cat << EOF
#!/usr/bin/env bash
# $2
case "\$1" in
  version) echo "flynnosd $1" ;;
  health) [ ! -e "\$BOX/broken" ] || exit 1; exit $rc ;;
  state) if [ -e "\$BOX/full" ]; then echo read_only; else echo $state; fi ;;
  status)
    "\$BOX/running" health || exit 1
    s=\$("\$BOX/running" state)
    echo "{\"status\":\"\$s\",\"version\":\"\$("\$BOX/running" version | cut -d' ' -f2)\"}"
    # old-exit in the box: version 1 is from before exit 4
    [ "\$s" != read_only ] || { [ -e "\$BOX/old-exit" ] && [ "\$("\$BOX/running" version)" = "flynnosd 1" ]; } || exit 4 ;;
esac
EOF
}
release() { # $1 = sha, $2 = version, $3 = ok, sick or HANG, $4 = commit time: the newest build
  local t=flynnos-aarch64-linux-$1 b
  rm -rf "${x:?}/rel" "${x:?}/pkg/$t"
  mkdir -p "$x/rel" "$x/pkg/$t/web"
  for b in $all_bins; do printf '#!/usr/bin/env bash\n# %s\n' "$2" > "$x/pkg/$t/$b"; done
  daemon "$2" "$3" > "$x/pkg/$t/flynnosd"
  mcp "$2" "${MCP_NEW:-ok}" > "$x/pkg/$t/flynnos-mcp"
  chmod +x "$x/pkg/$t/flynnos-mcp"
  cp "$x/pkg/libpdfium.so" "$x/pkg/$t/"
  (cd "$x/pkg/$t" && sha256sum libpdfium.so > PDFIUM.sha256)
  echo "$1 ${4:-1700000000}" > "$x/pkg/$t/VERSION"
  echo web > "$x/pkg/$t/web/index.html"
  printf '{"build_id":"%s00000"}\n' "$1" > "$x/pkg/$t/web/build.json"
  tar -czf "$x/rel/$t.tar.gz" -C "$x/pkg" "$t"
  (cd "$x/rel" && sha256sum "$t.tar.gz" > SHA256SUMS)
}
box() { # $1 = ok or sick: version 1 (build aaaaaaa) is installed and running
  rm -rf "${x:?}/bin" "${x:?}/lib" "${x:?}/state" "${x:?}/web" "${x:?}/caddy-down" "${x:?}/stopped" "${x:?}/full" "${x:?}/old-exit" "${x:?}/blip" "${x:?}/broken"
  mkdir -p "$x/bin" "$x/lib" "$x/state" "$x/web/aaaaaaa00000"
  local b
  # tentacle-fleet is not there yet: a rollback takes the new one away again
  for b in $all_bins; do [ "$b" = tentacle-fleet ] || printf '#!/usr/bin/env bash\n# 1\n' > "$x/bin/$b"; done
  daemon 1 "$1" > "$x/bin/flynnosd"
  mcp 1 ok > "$x/bin/flynnos-mcp"
  rm -f "$x/sides" "$x"/dead-* "$x/cold" "$x/flaky"
  chmod +x "$x"/bin/*
  cp "$x/bin/flynnosd" "$x/running"
  echo "old library" > "$x/lib/libpdfium.so"
  echo old > "$x/web/aaaaaaa00000/index.html"
  echo '{"build_id":"aaaaaaa00000"}' > "$x/web/aaaaaaa00000/build.json"
  ln -s "$x/web/aaaaaaa00000" "$x/web/current"
  echo "aaaaaaa 1600000000" > "$x/state/arcade-build"
}
up() { # one AUTO=1 run on the box, with extra env words
  : > "$x/log"
  # what a killed run left behind may hold the lock for a moment
  [ ! -e "$x/state/arcade-update.lock" ] || flock -w 10 "$x/state/arcade-update.lock" true
  env PATH="$x/stub:$PATH" STUB_LOG="$x/log" BOX="$x" STATE_DIR="$x/state" BIN_DIR="$x/bin" LIB_DIR="$x/lib" \
    WEB_ROOT="$x/web" CREDENTIALS_DIRECTORY="$w/creds" PORTAL_URL=https://portal.example.invalid AUTO=1 \
    UPDATER_PATH="$x/host/flynnos-arcade-update" UNIT_DIR="$x/host" \
    STATUS_TRIES=2 RESTART_TIMEOUT=2 "$@" \
    bash -c 'echo $$ > "$BOX/pid"; exec bash "$BOX/update.sh"' > "$x/out" 2> "$x/err"
}
says() { grep -q -- "$2" "$x/out" || no "$1: the journal does not say '$2': $(cat "$x/out")"; }
is_new() { # $1 = case: version 2 (build bbbbbbb) is installed, running and recorded
  grep -q 'flynnosd 2' "$x/running" || no "$1: the new flynnosd is not running"
  grep -q '^# 2' "$x/bin/flynnos-mcp" || no "$1: the new flynnos-mcp is not installed"
  [ "$(readlink "$x/web/current")" = "$x/web/bbbbbbb00000" ] || no "$1: the new web build is not live"
  grep -q '^bbbbbbb ' "$x/state/arcade-build" || no "$1: the new build is not recorded"
  [ ! -e "$x/state/arcade-pending" ] || no "$1: the pending file was left"
  [ ! -e "$x/bin/flynnosd.undo" ] || no "$1: the .undo copies were left"
}
is_old() { # $1 = case, $2 = "part" when the web step was made to fail: version 1 is back
  grep -q 'flynnosd 1' "$x/running" || no "$1: the old flynnosd is not running"
  cmp -s "$x/running" "$x/bin/flynnosd" || no "$1: the old flynnosd is not installed"
  grep -q '^# 1' "$x/bin/flynnos-mcp" || no "$1: the old flynnos-mcp is not installed"
  grep -q old "$x/lib/libpdfium.so" || no "$1: the old libpdfium is not installed"
  [ ! -e "$x/bin/tentacle-fleet" ] || no "$1: a binary the box did not have was left"
  grep -q '^aaaaaaa ' "$x/state/arcade-build" || no "$1: the recorded build changed"
  [ "${2:-}" != part ] || return 0
  [ "$(readlink "$x/web/current")" = "$x/web/aaaaaaa00000" ] || no "$1: the old web build is not live"
  [ ! -e "$x/state/arcade-pending" ] || no "$1: the pending file was left"
  [ ! -e "$x/bin/flynnosd.undo" ] || no "$1: the .undo copies were left"
}
listed() { grep -c '^bbbbbbb ' "$x/state/arcade-failed" 2> /dev/null || true; }

# a good build on a healthy box
release bbbbbbb 2 ok
box ok
up || no "good build: exit $? $(cat "$x/out" "$x/err")"
is_new "good build"
grep -q 'flynnosd 1' "$x/bin/flynnosd.prev" || no "good build: .prev is not the old one"

# FT-1870: a list from a cache that names an older build installs nothing and
# lists nothing, is not downloaded twice, and fails only when it lasts
release bbbbbbb 2 ok
box ok
rm -f "$x/state/arcade-failed"
up || no "before the stale list: exit $? $(cat "$x/out" "$x/err")"
release 0000001 0 ok 1500000000
# an older build with another libpdfium pin must not be refused for good
echo "another library" > "$x/pkg/flynnos-aarch64-linux-0000001/libpdfium.so"
(cd "$x/rel" && tar -czf flynnos-aarch64-linux-0000001.tar.gz -C "$x/pkg" flynnos-aarch64-linux-0000001 \
  && sha256sum flynnos-aarch64-linux-0000001.tar.gz > SHA256SUMS)
for t in 1 2; do
  up || no "older build, run $t: exit $? $(cat "$x/out" "$x/err")"
  says "older build, run $t" 'publishing in progress (the release names build 0000001, older than the installed bbbbbbb)'
  is_new "older build, run $t"
  grep -q 'restart flynnosd' "$x/log" && no "older build, run $t: restarted"
  [ ! -e "$x/state/arcade-failed" ] || no "older build, run $t: listed"
done
grep -q 'flynnos-aarch64-linux' "$x/log" && no "older build: downloaded again"
echo "$(($(date +%s) - 960)) $(($(date +%s) - 60))" > "$x/state/arcade-publishing"
up && no "older build for 16 minutes did not fail"
says "older build, stuck" 'publishing is stuck for 16 minutes: the release names build 0000001'
is_new "older build, stuck"
# the list names a tarball that is gone
rm "$x/rel/flynnos-aarch64-linux-0000001.tar.gz" "$x/state/arcade-older" "$x/state/arcade-publishing"
up || no "tarball gone: exit $? $(cat "$x/out" "$x/err")"
says "tarball gone" 'publishing in progress (flynnos-aarch64-linux-0000001.tar.gz is not in the release'
is_new "tarball gone"
# the publish finishes: the newer build goes in and the wait is over
release ccccccc 3 ok 1800000000
up || no "publish finished: exit $? $(cat "$x/out" "$x/err")"
grep -q 'flynnosd 3' "$x/running" || no "publish finished: the newer build is not running"
[ ! -e "$x/state/arcade-publishing" ] || no "publish finished: the wait was not ended"

# FT-1870: by hand an older build is refused but not listed, and FORCE=1 still
# goes back to it; the build left behind is then not taken for an older one
release bbbbbbb 2 ok
box ok
up || no "before the rollback by hand: exit $?"
release 0000001 0 ok 1500000000
up || no "stale before the rollback by hand: exit $?"
up AUTO=0 && no "by hand, older build without FORCE: exit 0"
grep -q 'refusing a downgrade' "$x/err" || no "by hand, older build: not said: $(cat "$x/err")"
[ ! -e "$x/state/arcade-failed" ] || no "by hand, older build: listed"
up AUTO=0 FORCE=1 || no "rollback by hand: exit $? $(cat "$x/out" "$x/err")"
grep -q 'flynnosd 0' "$x/running" || no "rollback by hand: the older build is not running"
release bbbbbbb 2 ok
up || no "after the rollback by hand: exit $? $(cat "$x/out" "$x/err")"
is_new "after the rollback by hand"

# FT-1614: a build that hangs before it is ready is given up on and rolled back
release bbbbbbb 2 HANG
box ok
up && no "hung build: exit 0"
is_old "hung build"
says "hung build" 'rolled back bbbbbbb'
up || no "hung build: the next run failed"
grep -q 'restart flynnosd' "$x/log" && no "hung build: it was tried again"

# FT-1614: a stop signal in the middle rolls back in the same run
release bbbbbbb 2 ok
box ok
up KILL_AT_RESTART=TERM && no "stop signal: exit 0"
grep -q 'interrupted:' "$x/state/arcade-failed" || no "stop signal: the build was not listed"
is_old "stop signal"

# FT-1614: killed hard after the files were replaced: the next run undoes it, the
# one after that gives the build its second try
box ok
up KILL_AT_RESTART=KILL && no "hard kill: exit 0"
[ -e "$x/state/arcade-pending" ] || no "hard kill: no pending file"
cmp -s "$x/bin/flynnosd" "$x/pkg/flynnos-aarch64-linux-bbbbbbb/flynnosd" || no "hard kill: the test did not stop half way"
up && no "hard kill: the run that undid it exited 0"
is_old "hard kill"
[ "$(listed)" = 1 ] || no "hard kill: listed $(listed) times, not once"
up || no "hard kill: the second try failed: $(cat "$x/out")"
is_new "hard kill, second try"
# cut off twice: not a third time
box ok
for _ in 1 2; do up KILL_AT_RESTART=KILL; up; done
[ "$(listed)" = 2 ] || no "cut off twice: listed $(listed) times"
up || no "cut off twice: exit $?"
is_old "cut off twice"

# FT-1614: a power cut after which the new build came up healthy: it is kept
box ok
up KILL_AT_RESTART=KILL
cp "$x/bin/flynnosd" "$x/running"
up || no "power cut: exit $? $(cat "$x/out")"
is_new "power cut"
says "power cut" 'finished an interrupted update'
[ ! -e "$x/state/arcade-failed" ] || no "power cut: a healthy build was listed"

# FT-1614: cut off after the build was proven healthy, before it was recorded:
# the next run records it and does not install it again
box ok
up FAIL='tee */arcade-build' && no "not recorded: exit 0"
[ -e "$x/state/arcade-pending" ] || no "not recorded: no pending file"
up || no "not recorded: the next run failed: $(cat "$x/out")"
is_new "not recorded"
grep -q 'restart flynnosd' "$x/log" && no "not recorded: it was installed again"
grep -q 'flynnosd 1' "$x/bin/flynnosd.prev" || no "not recorded: .prev is not the old one"

# FT-1615: a broken box takes the newer build, and says how it started
box sick
echo "last good one" > "$x/bin/flynnosd.prev"
up || no "fix on a broken box: exit $? $(cat "$x/out")"
is_new "fix on a broken box"
says "fix on a broken box" 'WARNING: the running install is NOT HEALTHY'
grep -q 'last good one' "$x/bin/flynnosd.prev" || no "fix on a broken box: the last good .prev was overwritten"

# FT-1615: the newer build is broken too: the files from before go back (not
# .prev), every later run fails without touching anything, and a newer build goes in
release bbbbbbb 2 sick
box sick
echo "last good one" > "$x/bin/flynnosd.prev"
up && no "both broken: exit 0"
is_old "both broken"
says "both broken" 'rollback FAILED for bbbbbbb'
cp "$x/state/arcade-update.log" "$x/log.before"
up && no "both broken: the next run exited 0"
says "both broken, next run" 'NOT HEALTHY'
grep -q 'restart flynnosd' "$x/log" && no "both broken: the same build was tried again"
cmp -s "$x/log.before" "$x/state/arcade-update.log" || no "both broken: the next run overwrote the log"
sed -i 's/^bbbbbbb/ccccccc/' "$x/state/arcade-failed" # the listed one was another build
release bbbbbbb 2 ok
up || no "both broken: a newer build was not installed: $(cat "$x/out")"
is_new "both broken, newer build"

# FT-1615: only Caddy was down: the good build is rolled back, not blamed for good
box ok
echo "last good one" > "$x/bin/flynnosd.prev"
touch "$x/caddy-down"
up && no "Caddy down: exit 0"
is_old "Caddy down"
[ "$(cat "$x/bin/flynnosd.prev")" = "last good one" ] || no "Caddy down: the last good .prev was overwritten"
rm "$x/caddy-down"
up || no "Caddy back: exit $? $(cat "$x/out")"
is_new "Caddy back"
# Caddy breaks during the update and stays down: not blamed on the build for good
box ok
up CADDY_DIES=1 && no "Caddy dies: exit 0"
is_old "Caddy dies"
grep -q '^bbbbbbb [^ ]* unhealthy-box:' "$x/state/arcade-failed" || no "Caddy dies: listed as $(cat "$x/state/arcade-failed")"
rm "$x/caddy-down"
up || no "Caddy dies, then back: exit $? $(cat "$x/out")"
is_new "Caddy dies, then back"
# only the new web build is broken: that one is listed for good
box ok
up BAD_WEB=1 && no "bad web build: exit 0"
is_old "bad web build"
grep -q '^bbbbbbb [^ ]* rolled back:' "$x/state/arcade-failed" || no "bad web build: not listed for good"
up BAD_WEB=1 || no "bad web build: the next run failed"
grep -q 'restart flynnosd' "$x/log" && no "bad web build: it was tried again"

# somebody stopped flynnosd (restoring the data): nothing starts it
box ok
touch "$x/stopped"
up && no "stopped by hand: exit 0, so nobody hears that a build waits"
says "stopped by hand" 'is STOPPED'
grep -q 'restart flynnosd' "$x/log" && no "stopped by hand: it was started"
# the same with a cut-off update waiting: it is kept for when flynnosd runs again
box ok
up KILL_AT_RESTART=KILL
touch "$x/stopped"
up && no "stopped, update cut off: exit 0"
says "stopped, update cut off" 'is STOPPED'
grep -q 'restart flynnosd' "$x/log" && no "stopped, update cut off: it was started"
[ -e "$x/state/arcade-pending" ] || no "stopped, update cut off: the pending file is gone"
rm "$x/stopped"
up && no "started again: the run that undid it exited 0"
is_old "started again"

# FT-1623: the web step of the rollback fails: the others still run, and the
# next run finishes it
release bbbbbbb 2 sick
box ok
up FAIL='ln */aaaaaaa00000 */.current.new' && no "web step fails: exit 0"
is_old "web step fails" part
says "web step fails" 'NOT COMPLETE'
grep -q 'reset-failed flynnosd' "$x/log" || no "web step fails: the start limit was not reset"
[ -e "$x/state/arcade-pending" ] || no "web step fails: nothing is left for the next run"
up && no "web step fails: the run that finished the rollback exited 0"
is_old "web step fails, next run"
[ "$(listed)" = 1 ] || no "web step fails: listed $(listed) times, not once"
# FT-1623: no room for a copy (a full disk): the kept file itself goes back
box ok
up FAIL='cp -p *.prev *' && no "full disk: exit 0"
is_old "full disk"

# FT-1617: a build whose MCP does not answer, or cannot read, is rolled back
for bad in dead noread; do
  MCP_NEW=$bad release bbbbbbb 2 ok
  box ok
  up && no "MCP $bad: exit 0"
  is_old "MCP $bad"
  grep -q '^bbbbbbb [^ ]* soft-fail: the MCP check' "$x/state/arcade-failed" || no "MCP $bad: not listed"
done
# a flaky MCP check gets two more tries, then the build is refused
MCP_NEW=dead release bbbbbbb 2 ok
box ok
for t in 1 2 3; do
  up && no "soft fail, try $t: exit 0"
  is_old "soft fail, try $t"
  says "soft fail, try $t" "rolled back bbbbbbb: the MCP check failed (try $t of 3"
  [ "$(listed)" = "$t" ] || no "soft fail, try $t: listed $(listed) times"
done
up || no "soft fail, after the third: exit $? $(cat "$x/out")"
grep -q 'restart flynnosd' "$x/log" && no "soft fail: a fourth try"
# a build that passes on its second try is kept
MCP_NEW=flaky release bbbbbbb 2 ok
box ok
echo 3 > "$x/flaky" # every attempt of the first install
up && no "second try: the first exited 0"
says "second try" 'try 1 of 3'
up || no "second try: exit $? $(cat "$x/out" "$x/err")"
is_new "second try"
# MCP dead after rollback does not reinstall for ever: it is silent from each
# restart on, and answers again by the next run
release bbbbbbb 2 ok
box ok
for t in 1 2 3; do
  rm -f "$x/cold"
  up MCP_COLD=1 && no "cold MCP, try $t: exit 0"
  is_old "cold MCP, try $t"
done
grep -q 'unhealthy-box:' "$x/state/arcade-failed" && no "cold MCP: listed as unhealthy-box"
rm -f "$x/cold"
up MCP_COLD=1 || no "cold MCP, after the third: exit $?"
grep -q 'restart flynnosd' "$x/log" && no "cold MCP: it was installed again"
# MCP still cold at the retry's pre-check: the retry requires MCP and counts another soft failure
release bbbbbbb 2 ok
box ok
up MCP_COLD=1 && no "cold retry: the first try exited 0"
for t in 2 3; do
  up && no "cold retry, try $t: exit 0"
  is_old "cold retry, try $t"
  says "cold retry, try $t" "the MCP check failed (try $t of 3"
  grep -q 'MCP NOT checked' "$x/out" && no "cold retry, try $t: said it was not checked"
done
# a side unit of the first try, dead at the retry's pre-check, is still required
box ok
echo flynnos-periscope > "$x/sides"
up SIDE_DIES=flynnos-periscope && no "dead side unit on retry: the first try exited 0"
touch "$x/dead-flynnos-periscope"
up && no "dead side unit on retry: exit 0"
is_old "dead side unit on retry"
says "dead side unit on retry" 'the side unit check failed (try 2 of 3'
up || no "side unit back: exit $? $(cat "$x/out" "$x/err")"
is_new "side unit back"
# needs from every earlier try are required on the last try
box ok
echo flynnos-periscope > "$x/sides"
up NO_DOOR=1 SIDE_DIES=flynnos-periscope && no "needs of every try: try 1 exited 0"
up MCP_COLD=1 && no "needs of every try: try 2 exited 0"
up && no "needs of every try: try 3 exited 0, MCP was not required"
is_old "needs of every try"
says "needs of every try" 'the MCP check failed (try 3 of 3'
# the good build goes through the MCP check
release bbbbbbb 2 ok
box ok
up || no "MCP ok: exit $? $(cat "$x/out" "$x/err")"
grep -q 'mcp-door .*flynnos-mcp .*--read-only true --allow-tools get --join' "$x/log" || no "MCP ok: the check was not run"
grep -q 'MCP NOT checked' "$x/out" && no "MCP ok: said it was not checked"
# a check that cannot run on this box blames no build, and says so
box ok
up NO_DOOR=1 || no "no MCP door: exit $? $(cat "$x/out" "$x/err")"
is_new "no MCP door"
says "no MCP door" 'MCP NOT checked'
[ ! -e "$x/state/arcade-failed" ] || no "no MCP door: the build was listed"
# a cut-off update is not kept when MCP does not answer
MCP_NEW=dead release bbbbbbb 2 ok
box ok
up KILL_AT_RESTART=KILL
cp "$x/bin/flynnosd" "$x/running"
up && no "power cut, dead MCP: exit 0"
is_old "power cut, dead MCP"

# FT-1617: a side unit that ran before must still run
release bbbbbbb 2 ok
box ok
echo flynnos-periscope > "$x/sides"
up SIDE_DIES=flynnos-periscope && no "side unit dies: exit 0"
is_old "side unit dies"
grep -q '^systemctl restart flynnos-periscope' "$x/log" || no "side unit dies: it was not restarted after the rollback"
box ok
echo flynnos-periscope > "$x/sides"
up || no "side unit lives: exit $? $(cat "$x/out" "$x/err")"
is_new "side unit lives"

# FT-1622: an attestation that could not be checked lists nothing and the next
# run installs; one that does not match is refused for good
release bbbbbbb 2 ok
box ok
for e in 'HTTP 503: unavailable' 'dial tcp: network is unreachable' 'no attestations found' \
  'tls: failed to verify certificate' 'failed to choose verifier: public good verifier is not available'; do
  up ATTEST_ERR="$e" && no "attestation fault ($e): exit 0"
  is_old "attestation fault ($e)"
  [ ! -e "$x/state/arcade-failed" ] || no "attestation fault ($e): the build was listed"
  says "attestation fault ($e)" 'not listed'
done
up || no "attestation back: exit $? $(cat "$x/out")"
is_new "attestation back"
for e in 'verifying with issuer "sigstore.dev"' 'expected SourceRepositoryRef to be refs/heads/main, got refs/heads/x'; do
  box ok
  rm -f "$x/state/arcade-failed"
  up ATTEST_ERR="$e" && no "attestation mismatch ($e): exit 0"
  is_old "attestation mismatch ($e)"
  grep -q '^bbbbbbb .* attestation check failed' "$x/state/arcade-failed" || no "attestation mismatch ($e): not listed"
done

# FT-1629: a plain restart that fails on a healthy box
release bbbbbbb 2 sick
box ok
up && no "failed restart: exit 0"
is_old "failed restart"
# FT-1779: a build that comes up read-only is rolled back once, and says why
release bbbbbbb 2 readonly
box ok
up && no "read-only build: exit 0"
is_old "read-only build"
says "read-only build" 'READ-ONLY'
grep -q '^bbbbbbb [^ ]* rolled back:' "$x/state/arcade-failed" || no "read-only build: not listed as rolled back"
up || no "read-only build, next run: exit $?"
grep -q 'restart flynnosd' "$x/log" && no "read-only build: it was tried again"
# the disk fills during the update, so both builds are read-only: the box is at
# fault. Also with a previous build whose status still exits 0
for old in "" old-exit; do
  c="both read-only${old:+, $old}"
  release bbbbbbb 2 ok
  box ok
  [ -z "$old" ] || touch "$x/$old"
  up FILLS_DISK=1 && no "$c: exit 0"
  is_old "$c"
  says "$c" 'READ-ONLY'
  grep -q '^bbbbbbb [^ ]* unhealthy-box:' "$x/state/arcade-failed" || no "$c: not listed as unhealthy-box"
  grep -q ' rolled back:' "$x/state/arcade-failed" && no "$c: the build was blamed"
  up && no "$c, next run: exit 0"
  says "$c, next run" 'READ-ONLY'
  grep -q 'restart flynnosd' "$x/log" && no "$c, next run: restarted"
  grep -q 'flynnos-aarch64-linux' "$x/log" && no "$c, next run: downloaded"
done
# a newer build on a box that is still read-only goes in once, then waits
rm "$x/old-exit"
release ccccccc 3 ok
up && no "newer build, read-only box: exit 0"
is_old "newer build, read-only box"
grep -q '^ccccccc [^ ]* unhealthy-box:' "$x/state/arcade-failed" || no "newer build, read-only box: not listed as unhealthy-box"
up && no "newer build waits: exit 0"
says "newer build waits" 'READ-ONLY'
grep -q 'restart flynnosd' "$x/log" && no "newer build waits: restarted"
# space is freed: it gets its try and goes in
rm "$x/full"
up || no "disk freed: exit $? $(cat "$x/out" "$x/err")"
grep -q 'flynnosd 3' "$x/running" || no "disk freed: the newer build is not running"
# nothing new to install, but read-only: the run still fails
touch "$x/full"
up && no "up to date, read-only: exit 0"
says "up to date, read-only" 'READ-ONLY'
# the disk is full while the new files are staged: nothing was replaced
release bbbbbbb 2 ok
box ok
up FAIL='install -m 0755 */.flynnos-copy.new' && no "full disk at install: exit 0"
is_old "full disk at install"
[ ! -e "$x/bin/.flynnosd.new" ] || no "full disk at install: a staged file was left"
[ ! -e "$x/state/arcade-failed" ] || no "full disk at install: the build was listed"
# a tarball with a link in it is refused before anything is touched
ln -s /nowhere "$x/pkg/flynnos-aarch64-linux-bbbbbbb/extra"
(cd "$x/rel" && tar -czf flynnos-aarch64-linux-bbbbbbb.tar.gz -C "$x/pkg" flynnos-aarch64-linux-bbbbbbb \
  && sha256sum flynnos-aarch64-linux-bbbbbbb.tar.gz > SHA256SUMS)
box ok
up && no "link in the tarball: exit 0"
is_old "link in the tarball"
grep -q '^bbbbbbb .* something other than files' "$x/state/arcade-failed" || no "link in the tarball: not listed"

# FT-1708: a box that turns unhealthy at every install: 3 tries, then it waits
release bbbbbbb 2 ok
box ok
for t in 1 2 3; do
  up CADDY_DIES=1 && no "retry cap, try $t: exit 0"
  is_old "retry cap, try $t"
  rm "$x/caddy-down"
done
says "retry cap, third try" 'that was try 3 of 3'
for t in 1 2; do
  up && no "retry cap, after the third: exit 0"
  says "retry cap, after the third" 'NOT INSTALLED'
  grep -q 'restart flynnosd' "$x/log" && no "retry cap: it was tried again"
  grep -q 'flynnos-aarch64-linux' "$x/log" && no "retry cap: it was downloaded"
  is_old "retry cap, after the third"
done
# a restart by the owner gives one more try, and only one while the fault stays
echo 100 > "$x/invocation"
up CADDY_DIES=1 && no "retry cap, restarted: exit 0"
grep -q 'restart flynnosd' "$x/log" || no "retry cap, restarted: no new try"
rm "$x/caddy-down"
up && no "retry cap, restarted and still bad: exit 0"
grep -q 'restart flynnosd' "$x/log" && no "retry cap, restarted and still bad: tried twice"
# after the repair and a restart it goes in
echo 200 > "$x/invocation"
up || no "retry cap, repaired: exit $? $(cat "$x/out" "$x/err")"
is_new "retry cap, repaired"
# a newer build does not wait for a restart
box ok
rm -f "$x/state/arcade-failed"
for t in 1 2 3; do up CADDY_DIES=1; rm "$x/caddy-down"; done
release ccccccc 3 ok
up || no "retry cap, newer build: exit $? $(cat "$x/out" "$x/err")"
grep -q 'flynnosd 3' "$x/running" || no "retry cap, newer build: it is not running"

# FT-1708: a short Caddy blip at the restart does not cost a good build
release bbbbbbb 2 ok
box ok
rm -f "$x/state/arcade-failed"
up CADDY_BLIPS=3 || no "Caddy blip: exit $? $(cat "$x/out" "$x/err")"
is_new "Caddy blip"
[ ! -e "$x/state/arcade-failed" ] || no "Caddy blip: listed as $(cat "$x/state/arcade-failed")"

# FT-1708: a run by hand with the Portal down leaves the last good .prev alone
box ok
echo "last good one" > "$x/bin/flynnosd.prev"
touch "$x/caddy-down"
up AUTO=0 && no "by hand, Caddy down: exit 0"
is_old "by hand, Caddy down"
[ "$(cat "$x/bin/flynnosd.prev")" = "last good one" ] || no "by hand, Caddy down: the last good .prev was overwritten"

# FT-1708: the rollback of a healthy box is unhealthy too: later runs say so
release bbbbbbb 2 ok
box ok
rm -f "$x/state/arcade-failed"
up BREAKS=1 && no "unhealthy rollback: exit 0"
says "unhealthy rollback" 'rollback FAILED for bbbbbbb'
grep -q 'CANNOT READ' "$x/out" && no "unhealthy rollback: blamed the ledger with nothing in the journal"
for t in 1 2; do
  up && no "unhealthy rollback, later run: exit 0"
  says "unhealthy rollback, later run" 'NOT HEALTHY after the rollback'
  [ "$(wc -l < "$x/out")" = 1 ] || no "unhealthy rollback, later run: not one line: $(cat "$x/out")"
  grep -q 'restart flynnosd' "$x/log" && no "unhealthy rollback, later run: restarted"
done
# repaired: quiet again, and the bad build stays refused
rm "$x/broken"
up || no "unhealthy rollback, repaired: exit $? $(cat "$x/out")"
[ ! -s "$x/out" ] || no "unhealthy rollback, repaired: not quiet: $(cat "$x/out")"
grep -q 'restart flynnosd' "$x/log" && no "unhealthy rollback, repaired: restarted"

# FT-1624: after the rollback the previous build refuses the ledger: said
# plainly, without the journal's own lines. Its three start errors, made up
release bbbbbbb 2 sick
for why in 'ledger does not read: synthetic-detail' \
  'ledger has 2 records this version cannot read (first at seq 7)' \
  'the ledger is not usable: synthetic-detail'; do
  c="old build refuses ($why)"
  box ok
  rm -f "$x/state/arcade-failed"
  echo "error: the kernel did not start: $why" > "$x/journal"
  up BREAKS=1 && no "$c: exit 0"
  is_old "$c"
  says "$c" 'rollback FAILED for bbbbbbb'
  says "$c" '^flynnos-update: the previous build CANNOT READ newer records .*ledger NOT changed, no safety copy'
  grep -q 'ledger was NOT changed' "$x/state/arcade-update.log" || no "$c: the run's log does not say the ledger is untouched"
  grep -qE 'synthetic-detail|seq 7' "$x/out" "$x/state/arcade-update.log" && no "$c: a journal line was repeated"
  grep -q '^journalctl --namespace=flynnos -u flynnosd --since @[0-9]' "$x/log" || no "$c: the journal was not read from the rollback on"
done
# a rollback that works says nothing about the ledger, whatever the journal holds
box ok
rm -f "$x/state/arcade-failed"
up && no "rollback works: exit 0"
is_old "rollback works"
grep -q 'CANNOT READ' "$x/out" && no "rollback works: blamed the ledger"
rm -f "$x/journal"

# FT-1708: a run by hand with the Portal down still requires MCP of the new build
MCP_NEW=dead release bbbbbbb 2 ok
box ok
echo "last good one" > "$x/bin/flynnosd.prev"
touch "$x/caddy-down"
up AUTO=0 CADDY_BACK=1 && no "by hand, Portal down, MCP dead: exit 0"
is_old "by hand, Portal down, MCP dead"
grep -q '^bbbbbbb [^ ]* soft-fail: the MCP check' "$x/state/arcade-failed" || no "by hand, Portal down, MCP dead: not listed"
[ "$(cat "$x/bin/flynnosd.prev")" = "last good one" ] || no "by hand, Portal down, MCP dead: .prev was overwritten"

# FT-1708: the daemon dies while a blip is waited out: rolled back
release bbbbbbb 2 ok
box ok
up CADDY_BLIPS=3 DIES_IN_WAIT=1 && no "dies in the wait: exit 0"
is_old "dies in the wait"

# FT-1708: the disk is full when the third try notes the flynnosd start
box ok
for t in 1 2; do up CADDY_DIES=1; rm "$x/caddy-down"; done
up CADDY_DIES=1 FAIL='sed -i *run *' && no "cap, full disk: exit 0"
rm "$x/caddy-down"
[ "$(grep -c '\[run ' "$x/state/arcade-failed")" = 2 ] || no "cap, full disk: the test did not stop the third note"
up && no "cap, disk freed: tried without a restart"
grep -q 'restart flynnosd' "$x/log" && no "cap, disk freed: restarted"
echo 300 > "$x/invocation"
up || no "cap, disk freed and restarted: exit $? $(cat "$x/out" "$x/err")"
is_new "cap, disk freed and restarted"

# FT-1708: a line that a full disk cut off is not read as a refusal
release bbbbbbb 2 ok
for f in none 'sed -i *'; do
  box ok
  printf 'bbbbbbb 2026-01-01T00:00:00Z unheal' > "$x/state/arcade-failed"
  up FAIL="$f" || no "cut-off line ($f): exit $? $(cat "$x/out" "$x/err")"
  is_new "cut-off line ($f)"
done
# and it does not swallow the next line
release bbbbbbb 2 sick
box ok
printf 'ccccccc 2026-01-01T00:00:00Z rol' > "$x/state/arcade-failed"
up && no "after a cut-off line: exit 0"
grep -q '^bbbbbbb [^ ]* rolled back:' "$x/state/arcade-failed" || no "after a cut-off line: listed as $(cat "$x/state/arcade-failed")"
grep -q ccccccc "$x/state/arcade-failed" && no "after a cut-off line: it was kept"
up || no "after a cut-off line, next run: exit $?"
grep -q 'restart flynnosd' "$x/log" && no "after a cut-off line: tried again"

# FT-1620: hand-installed files that differ from the copies in the build are
# named, one line each, and nothing else happens. made-up file contents
host_names="arcade-update.sh:flynnos-arcade-update flynnos-update.service:flynnos-update.service
  flynnos-update.timer:flynnos-update.timer flynnos-tv-update.service:flynnos-tv-update.service"
host_release() { # a newest build that carries host/, installed here as it is there
  local t=flynnos-aarch64-linux-bbbbbbb pair
  release bbbbbbb 2 ok
  rm -rf "${x:?}/host"
  mkdir -p "$x/host" "$x/pkg/$t/host"
  for pair in $host_names; do
    echo "made-up ${pair%:*}" > "$x/pkg/$t/host/${pair%:*}"
    echo "made-up ${pair%:*}" > "$x/host/${pair#*:}"
  done
  # the build carries the template; the live Caddyfile is hand-edited
  echo "made-up template" > "$x/pkg/$t/host/Caddyfile.template"
  echo "made-up live Caddyfile" > "$x/host/Caddyfile"
  pack
}
pack() {
  local t=flynnos-aarch64-linux-bbbbbbb
  tar -czf "$x/rel/$t.tar.gz" -C "$x/pkg" "$t"
  (cd "$x/rel" && sha256sum "$t.tar.gz" > SHA256SUMS)
}
drift_lines() { grep -c 'differs from build bbbbbbb: install it by hand' "$x/out" || true; }
host_release
box ok
up || no "no drift: exit $? $(cat "$x/out" "$x/err")"
[ "$(drift_lines)" = 0 ] || no "no drift: $(cat "$x/out")"
for pair in $host_names; do
  f=${pair#*:}
  host_release
  box ok
  echo "older" > "$x/host/$f"
  up || no "drift in $f: exit $? $(cat "$x/out" "$x/err")"
  is_new "drift in $f"
  says "drift in $f" "^flynnos-update: installed $x/host/$f differs from build bbbbbbb: install it by hand"
  [ "$(drift_lines)" = 1 ] || no "drift in $f: $(cat "$x/out")"
  [ "$(cat "$x/host/$f")" = older ] || no "drift in $f: the installed file was changed"
done
# a file that is not installed here, and a build from before host/, say nothing
host_release
box ok
rm "$x/host/flynnos-tv-update.service"
up || no "unit not installed: exit $?"
[ "$(drift_lines)" = 0 ] || no "unit not installed: $(cat "$x/out")"
release bbbbbbb 2 ok
box ok
echo "older" > "$x/host/flynnos-update.timer"
up || no "build without host/: exit $?"
[ "$(drift_lines)" = 0 ] || no "build without host/: $(cat "$x/out")"
# a moved libpdfium pin: the old updater is named before the build is refused
host_release
box ok
echo "older" > "$x/host/flynnos-arcade-update"
echo "another library" > "$x/pkg/flynnos-aarch64-linux-bbbbbbb/libpdfium.so"
pack
up && no "pin moved: exit 0"
is_old "pin moved"
says "pin moved" "installed $x/host/flynnos-arcade-update differs from build bbbbbbb"
says "pin moved" 'not the pinned build'

# FT-1630: the newest build the updater would accept, for Home Assistant
offers() { # $1 = case, $2 = the line arcade-latest must hold ("" = no file)
  [ "$(cat "$x/state/arcade-latest" 2> /dev/null)" = "$2" ] || no "$1: arcade-latest holds '$(cat "$x/state/arcade-latest" 2> /dev/null)', not '$2'"
}
new="bbbbbbb 1700000000"
old_bad="aaaaaaa 1600000000 bbbbbbb"
release bbbbbbb 2 ok
box ok
up || no "latest: exit $? $(cat "$x/out" "$x/err")"
offers "latest, installed" "$new"
[ "$(stat -c %a "$x/state/arcade-latest")" = 644 ] || no "latest: not world readable"
[ ! -e "$x/state/arcade-latest.new" ] || no "latest: the temporary file was left"
inode=$(stat -c %i "$x/state/arcade-latest")
up || no "latest, nothing new: exit $?"
[ "$(stat -c %i "$x/state/arcade-latest")" = "$inode" ] || no "latest, nothing new: written again"
[ ! -s "$x/out" ] || no "latest, nothing new: not quiet: $(cat "$x/out")"
rm "$x/state/arcade-latest"
up || no "latest, file gone: exit $?"
offers "latest, up to date" "$new"
# held: the disk is full before anything is replaced
box ok
up FAIL='install -m 0755 */.flynnos-copy.new' && no "latest, held: exit 0"
offers "latest, held" "$new"
# failed for now (another try to come): still offered
MCP_NEW=dead release bbbbbbb 2 ok
box ok
up && no "latest, soft fail: exit 0"
offers "latest, soft fail" "$new"
# rolled back for good: the next run takes the offer back and names the build
release bbbbbbb 2 sick
box ok
rm -f "$x/state/arcade-failed"
up && no "latest, rolled back: exit 0"
offers "latest, rolled back" "$new"
up || no "latest, after the rollback: exit $? $(cat "$x/out")"
offers "latest, listed build" "$old_bad"
# refused: never offered
release bbbbbbb 2 ok
box ok
up ATTEST_ERR='verifying with issuer "sigstore.dev"' && no "latest, refused: exit 0"
offers "latest, refused" ""
up || no "latest, after the refusal: exit $?"
offers "latest, refused and listed" "$old_bad"
# not verified yet: not offered
box ok
up ATTEST_ERR='HTTP 503: unavailable' && no "latest, unchecked: exit 0"
offers "latest, unchecked" ""
# the file cannot be written: the update goes on as ever
box ok
up FAIL='tee */arcade-latest.new' || no "latest, write fails: exit $? $(cat "$x/out" "$x/err")"
is_new "latest, write fails"
box ok
mkdir "$x/state/arcade-latest"
up || no "latest, not writable: exit $? $(cat "$x/out" "$x/err")"
is_new "latest, not writable"
up || no "latest, not writable, up to date: exit $?"

# FT-1784: a build with or without flynnos-copy is accepted; only that binary
repack() { # $1 = sha: the newest build, packed again after its files changed
  local t=flynnos-aarch64-linux-$1
  tar -czf "$x/rel/$t.tar.gz" -C "$x/pkg" "$t"
  (cd "$x/rel" && sha256sum "$t.tar.gz" > SHA256SUMS)
}
without() { # $1 = sha, $2 = a binary the newest build does not carry
  rm "$x/pkg/flynnos-aarch64-linux-$1/$2"
  repack "$1"
}
copy_is() { # $1 = case, $2 = version of the installed flynnos-copy, $3 = of its .prev
  grep -qx "# $2" "$x/bin/flynnos-copy" || no "$1: flynnos-copy is not version $2"
  grep -qx "# $3" "$x/bin/flynnos-copy.prev" || no "$1: flynnos-copy.prev is not version $3"
  [ ! -e "$x/bin/.flynnos-copy.new" ] || no "$1: a staged flynnos-copy was left"
}
old_copy_box() { # box ok, with a flynnos-copy.prev from an earlier update
  box ok
  printf '#!/usr/bin/env bash\n# 0\n' > "$x/bin/flynnos-copy.prev"
}

# with it: installed, .prev kept, and it must run here
release bbbbbbb 2 ok
old_copy_box
up || no "with copy: exit $? $(cat "$x/out" "$x/err")"
is_new "with copy"
copy_is "with copy" 2 1
release bbbbbbb 2 ok
printf '#!/usr/bin/env bash\nexit 1\n' > "$x/pkg/flynnos-aarch64-linux-bbbbbbb/flynnos-copy"
repack bbbbbbb
old_copy_box
up && no "copy does not run: exit 0"
is_old "copy does not run"
says "copy does not run" 'the new flynnos-copy does not run on this machine'
copy_is "copy does not run" 1 0

# without it: accepted, the installed one and its .prev are left alone
release bbbbbbb 2 ok
without bbbbbbb flynnos-copy
old_copy_box
up || no "without copy: exit $? $(cat "$x/out" "$x/err")"
is_new "without copy"
copy_is "without copy" 1 0
grep -q 'flynnos-copy is not in this build' "$x/state/arcade-update.log" || no "without copy: not said"
# and none appears on a box that has none
box ok
rm "$x/bin/flynnos-copy"
up || no "without copy, clean box: exit $? $(cat "$x/out" "$x/err")"
is_new "without copy, clean box"
[ ! -e "$x/bin/flynnos-copy" ] && [ ! -e "$x/bin/flynnos-copy.prev" ] || no "without copy, clean box: a flynnos-copy appeared"

# from a build with it to one without that fails: rolled back, the copy never moved
release bbbbbbb 2 sick
without bbbbbbb flynnos-copy
old_copy_box
up && no "without copy, sick: exit 0"
is_old "without copy, sick"
says "without copy, sick" 'rolled back bbbbbbb'
copy_is "without copy, sick" 1 0
# cut off half way, undone by the next run, and in by the one after
release bbbbbbb 2 ok
without bbbbbbb flynnos-copy
old_copy_box
up KILL_AT_RESTART=KILL && no "without copy, cut off: exit 0"
up && no "without copy, cut off: the run that undid it exited 0"
is_old "without copy, cut off"
copy_is "without copy, cut off" 1 0
up || no "without copy, second try: exit $? $(cat "$x/out" "$x/err")"
is_new "without copy, second try"
copy_is "without copy, second try" 1 0

# and back: from a build without it to one with it, which fails, then one that works
release ccccccc 3 sick
up && no "copy returns, sick: exit 0"
says "copy returns, sick" 'rolled back ccccccc'
grep -q 'flynnosd 2' "$x/running" || no "copy returns, sick: build bbbbbbb is not running"
grep -q '^# 2' "$x/bin/flynnos-mcp" || no "copy returns, sick: flynnos-mcp is not version 2"
copy_is "copy returns, sick" 1 1
release ddddddd 4 ok
up || no "copy returns: exit $? $(cat "$x/out" "$x/err")"
grep -q 'flynnosd 4' "$x/running" || no "copy returns: the new flynnosd is not running"
copy_is "copy returns" 4 1
# on a box that has none, a failed build takes the one it brought away again
release bbbbbbb 2 sick
box ok
rm "$x/bin/flynnos-copy"
up && no "copy returns to a clean box, sick: exit 0"
is_old "copy returns to a clean box, sick"
[ ! -e "$x/bin/flynnos-copy" ] || no "copy returns to a clean box, sick: flynnos-copy was left"

# these still have to be there
for b in flynnosd flynnos-mcp flynnos-preview flynnos-previewd flynnos-periscope flynnos; do
  release bbbbbbb 2 ok
  without bbbbbbb "$b"
  box ok
  up && no "without $b: exit 0"
  is_old "without $b"
  says "without $b" "refused bbbbbbb: $b is missing or not a regular file"
done
# the name is in the tarball but there is no file under it
release bbbbbbb 2 ok
rm "$x/pkg/flynnos-aarch64-linux-bbbbbbb/flynnos-copy"
mkdir "$x/pkg/flynnos-aarch64-linux-bbbbbbb/flynnos-copy"
repack bbbbbbb
box ok
up && no "copy is a folder: exit 0"
is_old "copy is a folder"
says "copy is a folder" 'refused bbbbbbb: flynnos-copy is missing or not a regular file'

[ "$fail" = 0 ] && echo "arcade-update tests: ok"
exit "$fail"
