#!/usr/bin/env bash
# Tests for the unattended mode of scripts/arcade-update.sh (AUTO=1): the
# guards that run before anything is installed. curl, gh, sudo, systemctl
# and date are stubs on PATH; nothing leaves the machine and nothing is
# installed. Needs Linux on aarch64 (the arcade-build runner). Run from the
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

# the running install is unhealthy: one skip line, nothing fetched or listed
run SVC_UP=0 || no "unhealthy: exit $?"
grep -qx "flynnos-update: skip $sha: .*nothing changed" "$w/out" || no "unhealthy: no skip line: $(cat "$w/out")"
[ "$(grep -c . "$w/out")" = 1 ] || no "unhealthy: more than one journal line"
fetched "flynnos-aarch64-linux-$sha.tar.gz" && no "unhealthy: the tarball was fetched"
[ ! -e "$w/state/arcade-failed" ] || no "unhealthy: the build was listed"
grep -q 'not healthy' "$w/state/arcade-update.log" || no "unhealthy: the run's log was not kept"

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
# HTTP error (404) fails at once; a good fetch resets the count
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
run CURL_RC=22 CURL_CODE=404 && no "HTTP 404 did not fail"
grep -q 'flynnos-update: failed: download failed' "$w/out" || no "404: no failed line"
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

[ "$fail" = 0 ] && echo "arcade-update tests: ok"
exit "$fail"
