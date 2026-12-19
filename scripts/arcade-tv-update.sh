#!/usr/bin/env bash
# Install a new FlynnOS TV app (apps/firetv) on the TVs ARCADE can reach (FT-773).
#
# Run on ARCADE as the user that keeps the TV keys and the signing key
# (claude): by flynnos-tv-update.service, which scripts/arcade-update.sh starts
# after it installs a build and a timer repeats. Needs: adb, apksigner (Android
# build-tools), gh, flock.
#
# What it does:
#   1. takes one lock, so two runs never overlap;
#   2. fetches the newest `firetv` workflow run on main that succeeded
#      (artifact flynnos-tv-unsigned: the aligned unsigned APK and
#      version.txt, the Android versionCode of that build);
#   2b. verifies the build's attestation (`gh attestation verify`, signer
#      firetv.yml on main) and refuses the whole run on failure;
#   3. signs the APK with the keystore the config names (the same key as every
#      earlier build, so `install -r` keeps the TV's pairing and sign-ins);
#   4. for each TV in the TV list: `adb connect`; reads versionName from
#      `dumpsys package`; only when the build is newer: `install -r`, starts
#      the listener (it stays stopped after an install until it is started),
#      checks the new versionName and that the listener's port answers;
#   5. an unreachable TV is skipped, never an error; a TV that fails goes on
#      the failed list; the other TVs go on. One result line per run (reached,
#      updated, skipped, failed, with the TV names) goes to the journal and to
#      STATE_DIR/tv-update.log.
#
# Config (a file of VAR=value lines, /etc/flynnos/tv-update.env, read by the
# unit; it names files, never holds a key):
#   TV_LIST_FILE        lines `name host` or `name host:port` (ADB's port,
#                       default 5555); `#` starts a comment. The TVs' names
#                       and addresses stay on ARCADE, not in the repository.
#   TV_KEYSTORE         the signing keystore (a path)
#   TV_KEYSTORE_PASS    a file holding the keystore's password
#   TV_KEY_ALIAS        the key's alias (optional)
#   TV_GH_TOKEN_FILE    a file holding a read-only GitHub token. Default: the
#                       update's own token, handed over by systemd as the
#                       credential gh-token ($CREDENTIALS_DIRECTORY/gh-token,
#                       from /etc/flynnos/secrets/gh-token): no new token.
#   STATE_DIR           default ~/.flynnos-tv
#   TV_APK_DIR          use this folder (flynnos-tv-unsigned.apk, version.txt)
#                       instead of fetching one; for tests
#   ADB, APKSIGNER, GH  the programs (default: found on PATH)
# The key and the password are only ever passed as file names; nothing here
# reads or prints them.
set -uo pipefail

PKG=com.flynnos.tv
SERVICE=$PKG/.ListenService
LISTEN_PORT=${TV_LISTEN_PORT:-8765}
REPO=${REPO:-PlotNode-Field-Robotics/flynnos}
ADB=${ADB:-adb}
APKSIGNER=${APKSIGNER:-apksigner}
GH=${GH:-gh}
STATE_DIR=${STATE_DIR:-$HOME/.flynnos-tv}
TV_LIST_FILE=${TV_LIST_FILE:-$STATE_DIR/tvs}
TV_APK_DIR=${TV_APK_DIR:-}
ADB_TIMEOUT=${ADB_TIMEOUT:-30}
LISTEN_TRIES=${LISTEN_TRIES:-10}
LISTEN_WAIT=${LISTEN_WAIT:-2}
LOG="$STATE_DIR/tv-update.log"

say() { printf '%s\n' "$*"; }
journal() { printf 'flynnos-tv-update: %s\n' "$*"; }
die() {
  printf 'error: %s\n' "$*" >&2
  journal "failed: $*"
  exit 1
}

# stdin from /dev/null: a real `adb shell` reads stdin and would swallow the
# rest of the TV list the loop below is reading
adb() { timeout "$ADB_TIMEOUT" "$ADB" "$@" < /dev/null; }

[ -n "${TV_KEYSTORE:-}" ] && [ -n "${TV_KEYSTORE_PASS:-}" ] || die "TV_KEYSTORE and TV_KEYSTORE_PASS (file names) are not set"
[ -f "$TV_KEYSTORE" ] && [ -f "$TV_KEYSTORE_PASS" ] || die "the keystore or its password file is missing"
[ -f "$TV_LIST_FILE" ] || die "no TV list at $TV_LIST_FILE"

mkdir -p "$STATE_DIR"
exec 9> "$STATE_DIR/tv-update.lock"
flock -n 9 || { say "another run holds the lock"; exit 0; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# 1. the build: fetched, or the folder TV_APK_DIR names. The token is needed by
# gh for the download and for `gh attestation verify`; it is dropped after the
# verify loop below, before anything is signed or sent to a TV.
TV_GH_TOKEN_FILE=${TV_GH_TOKEN_FILE:-${CREDENTIALS_DIRECTORY:+$CREDENTIALS_DIRECTORY/gh-token}}
if [ -n "${TV_GH_TOKEN_FILE:-}" ] && [ -f "$TV_GH_TOKEN_FILE" ]; then GH_TOKEN=$(cat "$TV_GH_TOKEN_FILE"); export GH_TOKEN; fi
if [ -n "$TV_APK_DIR" ]; then
  src=$TV_APK_DIR
else
  src="$work/dl"
  mkdir -p "$src"
  run=$("$GH" run list --repo "$REPO" --workflow firetv.yml --branch main --event push \
    --status success --limit 1 --json databaseId --jq '.[0].databaseId // empty') || die "could not list the firetv runs"
  [ -n "$run" ] || { say "no successful firetv run on main yet"; exit 0; }
  "$GH" run download "$run" --repo "$REPO" -n flynnos-tv-unsigned -D "$src" > /dev/null || die "could not download the TV app build (run $run)"
fi
[ -f "$src/flynnos-tv-unsigned.apk" ] || die "the build has no flynnos-tv-unsigned.apk"
code=$(tr -d '[:space:]' < "$src/version.txt" 2> /dev/null || true)
case "$code" in '' | *[!0-9]*) die "the build's version.txt is not a number" ;; esac
want="0.1.$code"

# 1b. the build must carry a build-provenance attestation from this repo's
# firetv workflow on main (the APK and version.txt both); anything else, or an
# older run with no attestation, is refused before anything is signed
for f in flynnos-tv-unsigned.apk version.txt; do
  "$GH" attestation verify "$src/$f" --repo "$REPO" \
    --signer-workflow "$REPO/.github/workflows/firetv.yml" --source-ref refs/heads/main > /dev/null 2>&1 \
    || die "the TV build's attestation check failed for $f: nothing is signed or installed"
done
unset GH_TOKEN

# 2. sign (same key as every earlier build)
sign_args=(sign --ks "$TV_KEYSTORE" --ks-pass "file:$TV_KEYSTORE_PASS")
[ -z "${TV_KEY_ALIAS:-}" ] || sign_args+=(--ks-key-alias "$TV_KEY_ALIAS")
signed="$work/flynnos-tv.apk"
"$APKSIGNER" "${sign_args[@]}" --out "$signed" "$src/flynnos-tv-unsigned.apk" > "$work/sign.out" 2>&1 || die "apksigner failed to sign the build"
[ -s "$signed" ] || die "apksigner made no APK"

# 3. each TV. No `set -e` on purpose: one TV's failure is recorded and the loop
# goes on to the next, so every TV is tried and the run's result is the final
# failed-list check, not the first error.
reached=() updated=() skipped=() failed=()
installed_version() { # $1 serial: the versionName, empty when none
  adb -s "$1" shell dumpsys package "$PKG" 2> /dev/null | tr -d '\r' | sed -n 's/^ *versionName=//p' | head -n 1
}
listener_answers() { # $1 host
  local i
  for ((i = 0; i < LISTEN_TRIES; i++)); do
    (exec 3<> "/dev/tcp/$1/$LISTEN_PORT") 2> /dev/null && return 0
    sleep "$LISTEN_WAIT"
  done
  return 1
}
while read -r name addr _; do
  case "$name" in '' | '#'*) continue ;; esac
  [ -n "$addr" ] || { failed+=("$name (bad line in the TV list)"); continue; }
  host=${addr%%:*}
  port=5555
  case "$addr" in *:*) port=${addr##*:} ;; esac
  # names and hosts reach adb and /dev/tcp: refuse a leading "-" or anything
  # outside letters, digits and . _ : -
  case "$name$addr" in *[!A-Za-z0-9._:-]*) failed+=("a TV list line (refused: name or host has a character outside A-Za-z0-9._:-)"); continue ;; esac
  case "$name" in -*) failed+=("a TV list line (refused: name starts with -)"); continue ;; esac
  case "$addr" in -*) failed+=("$name (refused: host starts with -)"); continue ;; esac
  case "$port" in '' | *[!0-9]*) failed+=("$name (refused: bad port)"); continue ;; esac
  [ -n "$host" ] || { failed+=("$name (refused: no host)"); continue; }
  serial="$host:$port"
  out=$(adb connect "$serial" 2>&1 | tr -d '\r')
  case "$out" in
    *"connected to"* | *"already connected"*) ;;
    *) skipped+=("$name (unreachable)"); continue ;;
  esac
  reached+=("$name")
  have=$(installed_version "$serial")
  if [ -z "$have" ]; then
    skipped+=("$name (TV app not installed or no answer; pair it first)")
    continue
  fi
  have_code=${have##*.}
  case "$have_code" in '' | *[!0-9]*) failed+=("$name (unreadable version $have)"); continue ;; esac
  if [ "$have_code" -gt "$code" ]; then
    skipped+=("$name (newer than this build: $have, not downgraded)")
    continue
  fi
  if [ "$have_code" -eq "$code" ]; then
    skipped+=("$name (already $have)")
    continue
  fi
  res=$(adb -s "$serial" install -r "$signed" 2>&1 | tr -d '\r')
  case "$res" in
    *Success*) ;;
    *) failed+=("$name (install refused: $(printf '%s' "$res" | tail -n 1 | cut -c1-80))"); continue ;;
  esac
  # the listener stays stopped after install -r: start it again
  adb -s "$serial" shell "am start-foreground-service -n $SERVICE || am startservice -n $SERVICE" > /dev/null 2>&1
  now=$(installed_version "$serial")
  if [ "$now" != "$want" ]; then
    failed+=("$name (installed, but it reports ${now:-nothing}, not $want)")
  elif ! listener_answers "$host"; then
    failed+=("$name (installed $want, listener did not answer)")
  else
    updated+=("$name ($have to $want)")
  fi
done < "$TV_LIST_FILE"

join() { local IFS=', '; printf '%s' "$*"; }
line="build $want: reached ${#reached[@]}, updated ${#updated[@]}, skipped ${#skipped[@]}, failed ${#failed[@]}"
detail=""
[ ${#updated[@]} -eq 0 ] || detail="$detail; updated: $(join "${updated[@]}")"
[ ${#skipped[@]} -eq 0 ] || detail="$detail; skipped: $(join "${skipped[@]}")"
[ ${#failed[@]} -eq 0 ] || detail="$detail; failed: $(join "${failed[@]}")"
journal "$line$detail"
printf '%s %s%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" "$detail" >> "$LOG"
[ ${#failed[@]} -eq 0 ]
