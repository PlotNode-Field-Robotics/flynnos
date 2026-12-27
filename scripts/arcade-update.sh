#!/usr/bin/env bash
# Update flynnosd, flynnos-mcp, the config CLI (flynnos), the nightly copy (flynnos-copy), the preview worker
# and service (flynnos-preview, flynnos-previewd) and the pinned libpdfium on ARCADE from the rolling
# `arcade-latest` release.
#
# A build without flynnos-copy is accepted too (FT-1784): the installed one and
# its .prev stay as they are.
#
# Run as the normal user (flynn); it uses sudo only to install and restart.
# Needs: curl, sha256sum, tar, sudo, systemd, and gh (see "Trust").
#
# What it does:
#   1. downloads SHA256SUMS and the tarball it names from the arcade-latest release
#   2. verifies the checksum and the build attestation (signed by this repo's
#      arcade-build.yml workflow, on refs/heads/main)
#   3. checks the tarball (only regular files, no absolute or .. paths, expected
#      top directory), runs the new flynnosd (and checks the machine is aarch64)
#      before touching BIN_DIR, and refuses a downgrade unless FORCE=1
#   4. copies the working binaries to <name>.prev, installs the new ones atomically
#      (temp name in BIN_DIR, then mv); libpdfium goes to LIB_DIR/libpdfium.so,
#      0644 root:root, only if its sha256 is the pinned one (F-041)
#   5. restarts flynnosd and checks systemctl is-active, `flynnosd status`, the
#      version the daemon reports, that the running process is the new file, that
#      the side units that ran before still run, and MCP (as agents use it: a
#      hello, the tool list and one read, as the service user);
#      on any failure puts the previous files back, restarts, and exits 1.
#      If the previous build then does not start because it cannot read newer
#      records in the ledger, it says so; the ledger is never changed.
#      The MCP check is required only when it worked on the install before the
#      update, so a machine where it cannot run never blames a build for it.
#      A build that fails ONLY the MCP or side-unit check is rolled back and
#      listed "soft-fail:": it gets 3 tries in all, then it is refused
#   6. prints the version now running, and one line for each hand-installed file
#      (this script, the units of deploy/arcade-update) that differs from the
#      copy in the build's host/ folder, if it has one. A report only: nothing
#      is installed or restarted, and the run does not fail
#
# The Portal web app (web/ in the tarball) is part of the same release, so the
# UI and the API switch together:
#   - it is installed to WEB_ROOT/<build id>/ (root-owned, 0755/0644, so the
#     caddy user can read it), never over a build that is in use;
#   - the `current` link flips to it atomically (rename of a new link), just
#     before flynnosd restarts; `previous` keeps the build it replaced;
#   - if the update does not come up, `current` flips back to the old build
#     together with the previous binaries;
#   - the newest WEB_KEEP builds are kept (and whatever `current` and
#     `previous` name); older folders are removed.
#
# Trust: the checksum file comes from the same release as the tarball, so on its
# own it catches a bad download but NOT a tampered release. The attestation is the
# real check, so it is required: without `gh` the script refuses to install.
# Set REQUIRE_ATTESTATION=0 only to knowingly accept a checksum-only update.
# `gh attestation verify` needs a GitHub token even though the repo is public:
# run `gh auth login`, or export GH_TOKEN (a token with no scopes is enough).
#
# flynnos-mcp is started by clients (one process per session), so a running
# session keeps using the old binary until it is restarted.
#
# Every run, by hand or by the timer, takes one lock (flock on
# STATE_DIR/arcade-update.lock), so two runs never overlap.
#
# The release is replaced file by file, and GitHub's cache can serve the old
# SHA256SUMS for a while after. A list that names a file that is gone (HTTP
# 404), or a build older than the installed one (by the commit time in its
# attested VERSION file, never the list alone), is publishing in progress:
# unattended, the run says so and exits 0, and the next run tries again. When
# run after run has found that for PUBLISH_WAIT (15 minutes), one run fails;
# the ones after it say so and exit 0. The wait starts again after any run that
# found something else (a network failure aside), a pause of more than
# PUBLISH_GAP (5 minutes, so also the nightly quiet window) or a clock that
# went back. An older build is never installed without FORCE=1.
#
# An attestation that could not be checked (GitHub or Sigstore down, no
# attestation yet) installs nothing and lists nothing: the next run tries again.
# A build that was refused (bad checksum or attestation, a bad tarball, a
# binary that does not run here, a downgrade) or that was rolled back is
# written to STATE_DIR/arcade-failed and is never tried again by itself; a
# newer build is. FORCE=1, or deleting its line, tries it again by hand.
# Three kinds of line do not blame the build for good: "interrupted:" (tried once
# more), "soft-fail:" (every other check passed, but MCP or a side unit did not:
# tried again by later runs, the third such line for a build is final) and
# "unhealthy-box:" (the install was unhealthy before the update, or the Portal
# stayed down after the rollback: tried again when the install is healthy). MCP
# never makes a build "unhealthy-box:" and is not checked after a rollback.
# The "unhealthy-box:" lines of a build are its retry counter (SICK_TRIES, 3).
# After that many, a run on a healthy box fails with one line and installs
# nothing, until a newer build is there or flynnosd was restarted by somebody
# (the owner's repair, a reboot, the nightly backup): each restart gives one
# more try. "[run <id>]" on the line is the flynnosd start the rollback left.
# An empty file STATE_DIR/arcade-rollback-unhealthy-<sha> says the previous
# build was not healthy after the rollback either: while that build is the
# newest and the install is not healthy, every run fails and says so.
# A last line of arcade-failed with no newline is a write that a full disk cut
# off: it is not read, and it is dropped before the next line is added.
#
# While files are being replaced, STATE_DIR/arcade-pending says so (what is
# going in and how to undo it). It goes away only when the new build is proven
# healthy or every previous file is back. An error or a stop signal in between
# undoes the update at once; after a power cut or a kill -9 the next run finds
# the file and finishes the update (all files in place and healthy) or undoes it.
#
# Unattended mode (AUTO=1, deploy/arcade-update/flynnos-update.service, run as
# root by a timer every minute):
#   - reads SHA256SUMS first and exits quietly when that build is the one
#     installed or one on the failed list; nothing else is downloaded;
#   - the attestation is always required (REQUIRE_ATTESTATION=0 and FORCE=1
#     are refused); the GitHub token comes from the systemd credential
#     $CREDENTIALS_DIRECTORY/gh-token and is only given to `gh`;
#   - checks before it starts that the running install is healthy, including
#     through Caddy at PORTAL_URL. If it is not, it says so loudly and installs
#     the newer build anyway (a fix can only arrive that way); if that one is
#     not healthy either, exactly the files from before go back, and until the
#     box is healthy or a newer build is there every run fails (exit 1).
#     A flynnosd that is stopped (systemctl stop) is never started: nothing
#     changes, and the run fails while a build (or a cut-off update) waits;
#   - after the restart it checks the daemon (systemd, `flynnosd status`,
#     which reads the local /health, and the running file) and then the
#     Portal through Caddy: PORTAL_URL/api/v1/health, PORTAL_URL/api/v1/build
#     (the daemon's version and the web build it serves) and
#     PORTAL_URL/build.json (the web build Caddy serves); any failure rolls
#     back;
#   - stays off from 03:10 to 04:00 (sea-backup at 03:17 stops flynnosd; the
#     custody check runs from 03:30) and while sea-backup.service is running;
#   - writes one line to the journal for an install, a skip, a refusal or a
#     rollback (an up-to-date run writes nothing); the full output of the
#     last run is in STATE_DIR/arcade-update.log.
#
# Environment (all optional):
#   REPO=PlotNode-Field-Robotics/flynnos   TAG=arcade-latest
#   BIN_DIR=/usr/local/bin   SERVICE=flynnosd   LIB_DIR=/usr/local/lib/flynnos
#   STATE_DIR=/usr/local/share/flynnos      (remembers the installed build time,
#   and in arcade-latest the newest build, for Home Assistant's Install button)
#   REQUIRE_ATTESTATION=1   FORCE=0 (allow a downgrade, a reinstall or a failed build)
#   STATUS_TRIES=10   (one try per 2 seconds; the daemon needs a moment to come up)
#   RESTART_TIMEOUT=180   (seconds a restart may take: the unit itself has no limit)
#   FLYNNOS_DATA=/var/lib/flynnos/disc.seg   MCP_TIMEOUT=5   (the MCP check)
#   UPDATER_PATH=/usr/local/sbin/flynnos-arcade-update   UNIT_DIR=/etc/systemd/system
#   (the hand-installed files compared, step 6)
#   PUBLISH_WAIT=900   (AUTO=1: seconds "publishing in progress" may last)
#   PUBLISH_GAP=300    (AUTO=1: a longer pause between such runs starts it again)
#   WEB=1 (0 skips the web app)   WEB_ROOT=/srv/flynnos-portal   WEB_KEEP=4
#   AUTO=0 (1: the unattended mode above)
#   PORTAL_URL=https://<portal host>   (required with AUTO=1; by hand, optional:
#                                       when set, the Caddy checks run too)
set -euo pipefail

REPO=${REPO:-PlotNode-Field-Robotics/flynnos}
TAG=${TAG:-arcade-latest}
BIN_DIR=${BIN_DIR:-/usr/local/bin}
LIB_DIR=${LIB_DIR:-/usr/local/lib/flynnos}
SERVICE=${SERVICE:-flynnosd}
STATE_DIR=${STATE_DIR:-/usr/local/share/flynnos}
REQUIRE_ATTESTATION=${REQUIRE_ATTESTATION:-1}
FORCE=${FORCE:-0}
STATUS_TRIES=${STATUS_TRIES:-10}
RESTART_TIMEOUT=${RESTART_TIMEOUT:-180}
WEB=${WEB:-1}
WEB_ROOT=${WEB_ROOT:-/srv/flynnos-portal}
WEB_KEEP=${WEB_KEEP:-4}
AUTO=${AUTO:-0}
PORTAL_URL=${PORTAL_URL:-}
FLYNNOS_DATA=${FLYNNOS_DATA:-/var/lib/flynnos/disc.seg}
MCP_TIMEOUT=${MCP_TIMEOUT:-5}
UPDATER_PATH=${UPDATER_PATH:-/usr/local/sbin/flynnos-arcade-update}
UNIT_DIR=${UNIT_DIR:-/etc/systemd/system}
FAILED="$STATE_DIR/arcade-failed"
PENDING="$STATE_DIR/arcade-pending"
LOCK="$STATE_DIR/arcade-update.lock"
LOG="$STATE_DIR/arcade-update.log"
# "<first> <last> [told]": the run of "publishing in progress" results (see the top)
PUBLISHING="$STATE_DIR/arcade-publishing"
LATEST="$STATE_DIR/arcade-latest" # read by flynnosd: [ha_export] latest_file
keep_publishing=0 # 1: this run says nothing against that one
BINS="flynnosd flynnos-mcp flynnos-preview flynnos-previewd flynnos-copy flynnos-periscope flynnos-resolver flynnos tentacle-fleet"
# The one libpdfium build ARCADE runs: bblanchon/pdfium-binaries chromium/8193
# (linux-arm64) lib/libpdfium.so. Same pin as arcade-build.yml and
# flynnos-platform (PDFIUM_SHA256, which `flynnosd install` checks).
PDFIUM_SO_SHA256=4ced453aed02683e722630a75d1d71d8cf41da509b6bfbf4c328526132016e74
SICK_TRIES=3 # tries of one build that end as "unhealthy-box:"
BASE="https://github.com/$REPO/releases/download/$TAG"
SIGNER_WORKFLOW="$REPO/.github/workflows/arcade-build.yml"

case "$AUTO" in 0 | 1) ;; *) printf 'error: AUTO must be 0 or 1\n' >&2; exit 1 ;; esac
# AUTO=1: fd 3 is the journal (one line per run). Once the lock is held,
# stdout and stderr go to a temporary file, kept as $LOG only by a run that
# wrote a journal line (so the quiet runs every minute do not wipe it).
to_log=0
noted=0
run_log=""
[ "$AUTO" != 1 ] || exec 3>&1
say() { printf '%s\n' "$*"; }
err() { printf '%s\n' "$*" >&2; }
journal() {
  [ "$AUTO" = 1 ] || return 0
  noted=1
  printf 'flynnos-update: %s\n' "$*" >&3
}
# Unattended: a state that every run meets until somebody acts. The unit fails
# each time, but the log of the last run that did something is kept.
fail_again() {
  noted=2
  printf 'flynnos-update: failed: %s\n' "$*" >&3
  exit 1
}
die() {
  err "error: $*"
  # before the log is open, err already went to the journal
  [ "$to_log" != 1 ] || journal "failed: $*"
  exit 1
}

if [ "$(id -u)" -eq 0 ]; then
  [ "$AUTO" = 1 ] || die "run as your normal user (flynn), not root; sudo is used where needed (only the unattended mode, AUTO=1, runs as root)"
  # root (the systemd unit): the same commands, without sudo
  sudo() { "$@"; }
else
  command -v sudo > /dev/null || die "sudo is required"
fi
for c in curl sha256sum tar systemctl flock timeout; do command -v "$c" > /dev/null || die "$c is required"; done
[ "$(uname -m)" = aarch64 ] || die "this build is for aarch64, this machine is $(uname -m)"

if [ "$AUTO" = 1 ]; then
  [ "$REQUIRE_ATTESTATION" = 1 ] || die "AUTO=1 always checks the attestation (REQUIRE_ATTESTATION=0 is refused)"
  [ "$FORCE" != 1 ] || die "AUTO=1 never forces (FORCE=1 is for a run by hand)"
  host=${PORTAL_URL#https://}
  case "$PORTAL_URL" in https://?*) ;; *) die "AUTO=1 needs PORTAL_URL=https://<portal host> (the Portal through Caddy)" ;; esac
  case "$host" in *[!A-Za-z0-9.:-]* | .* | :*) die "PORTAL_URL must be https:// and a host name (optionally :port), nothing else" ;; esac
  # the quiet window: sea-backup stops flynnosd at 03:17, the custody check
  # (flynnosd verify) runs from 03:30; the timer skips it too
  now=$((10#$(date +%H%M)))
  if [ "$now" -ge 310 ] && [ "$now" -lt 400 ]; then journal "skip: quiet window 03:10-04:00 (sea-backup, verify)"; exit 0; fi
  if systemctl is-active --quiet sea-backup.service; then journal "skip: sea-backup is running"; exit 0; fi
fi

# One run at a time (a hand run and the timer included). The lock file is
# root's; any user may hold a lock on it through a read-only descriptor.
if [ ! -e "$LOCK" ]; then
  sudo mkdir -p "$STATE_DIR"
  sudo touch "$LOCK"
  sudo chmod 0644 "$LOCK"
fi
exec 9< "$LOCK"
if ! flock -n 9; then
  [ "$AUTO" != 1 ] || { journal "skip: another update is running"; exit 0; }
  die "another update is running (lock $LOCK)"
fi
work=$(mktemp -d)
installing=0 # 1 while $PENDING is there because of this run
cleanup() {
  rc=$?
  # any other result, a failure too, ends the run of "publishing" results
  [ "$keep_publishing" = 1 ] || [ ! -e "$PUBLISHING" ] || sudo rm -f "$PUBLISHING" || true
  # an error or a stop signal while the files were being replaced
  [ "$installing" != 1 ] || undo_update "interrupted: the update stopped half way (exit $rc)"
  rm -rf "$work"
  if [ -n "$run_log" ]; then
    # a stop with no line of its own (a download that failed, say)
    [ "$rc" = 0 ] || [ "$noted" != 0 ] || journal "failed (exit $rc); the run's output is in $LOG"
    [ "$noted" != 1 ] || cp "$run_log" "$LOG" 2> /dev/null || true
    rm -f "$run_log"
  fi
  for b in $BINS; do sudo rm -f "$BIN_DIR/.$b.new" 2> /dev/null || true; done
  sudo rm -f "$BIN_DIR/.gem.new" 2> /dev/null || true
  sudo rm -f "$LIB_DIR/.libpdfium.so.new" 2> /dev/null || true
  # the copies of an unhealthy install, once nothing needs them any more
  if [ ! -e "$PENDING" ]; then
    for b in $BINS; do sudo rm -f "$BIN_DIR/$b.undo" 2> /dev/null || true; done
    sudo rm -f "$LIB_DIR/libpdfium.so.undo" 2> /dev/null || true
  fi
  # a half-installed web build or link from an interrupted run
  if [ "$WEB" = 1 ]; then
    sudo rm -rf "$WEB_ROOT"/.new-* 2> /dev/null || true
    sudo rm -f "$WEB_ROOT/.current.new" "$WEB_ROOT/.previous.new" 2> /dev/null || true
  fi
}
trap cleanup EXIT
trap 'exit 143' TERM INT HUP PIPE # through cleanup, which undoes a half update
if [ "$AUTO" = 1 ]; then
  run_log=$(mktemp)
  exec > "$run_log" 2>&1
  to_log=1
  say "unattended run at $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  # the token reaches gh only: read it here, unset it after the attestation
  [ -n "${CREDENTIALS_DIRECTORY:-}" ] && [ -r "$CREDENTIALS_DIRECTORY/gh-token" ] \
    || die "no gh-token credential (the unit needs LoadCredential=gh-token:/etc/flynnos/secrets/gh-token)"
  GH_TOKEN=$(tr -d '[:space:]' < "$CREDENTIALS_DIRECTORY/gh-token")
  [ -n "$GH_TOKEN" ] || die "the gh-token credential is empty"
  export GH_TOKEN
  command -v gh > /dev/null || die "gh is required for AUTO=1 (the attestation check)"
fi

# Builds that failed or were rolled back: "<short sha> <UTC time> <why>" per line.
failed_lines() { # the complete lines of the failed list
  [ -r "$FAILED" ] || return 0
  if [ -n "$(tail -c 1 "$FAILED")" ]; then sed '$d' "$FAILED"; else cat "$FAILED"; fi
}
add_failed() { # $1 = sha, rest = why. A cut-off last line must not swallow this one.
  s=$1
  shift
  if [ -s "$FAILED" ] && [ -n "$(tail -c 1 "$FAILED")" ]; then
    # dropped; where that cannot be written, at least ended
    sudo sed -i '$d' "$FAILED" || echo | sudo tee -a "$FAILED" > /dev/null
  fi
  printf '%s %s %s\n' "$s" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" | sudo tee -a "$FAILED" > /dev/null
}
is_failed() {
  failed_lines | awk -v s="$1" '
    $1 != s || $3 == "unhealthy-box:" {next}
    $3 == "interrupted:" {n++; next}
    $3 == "soft-fail:" {m++; next}
    {f = 1}
    END {exit !(f || n > 1 || m > 2)}'
}
soft_try() { # which try of a soft-failing build this one is: 1, 2 or 3
  failed_lines | awk -v s="$1" '$1 == s && $3 == "soft-fail:" {n++} END {print n + 1}'
}
# $1 = which check: the line for the failed list
soft_why() {
  t=$(soft_try "$p_sha")
  printf 'soft-fail: %s failed (try %s of 3%s) [needs%s%s]' "$1" "$t" "$([ "$t" -lt 3 ] || printf ', not tried again')" \
    "$p_sides" "$([ "$p_mcp" != 1 ] || printf ' mcp')"
}
soft_needs() { # what any try of a soft-failing build required: side units, mcp
  failed_lines | awk -v s="$1" '$1 == s && $3 == "soft-fail:" && match($0, /\[needs[^]]*\]/) {print substr($0, RSTART + 6, RLENGTH - 7)}'
}
# rolled back on a box that was unhealthy before it: waits for a healthy box
is_waiting() { failed_lines | awk -v s="$1" '$1 == s && $3 == "unhealthy-box:" {f = 1} END {exit !f}'; }
# which start of flynnosd is running: it changes with every restart
run_id() { systemctl show -p InvocationID --value "$SERVICE" 2> /dev/null || true; }
sick_tries() {
  failed_lines | awk -v s="$1" '$1 == s && $3 == "unhealthy-box:" {n++} END {print n + 0}'
}
# out of tries, and nobody has restarted flynnosd since the last one (an id that
# cannot be read counts as no restart)
sick_capped() {
  failed_lines | awk -v s="$1" -v r="$(run_id)" -v max="$SICK_TRIES" '
    $1 == s && $3 == "unhealthy-box:" {
      n++
      last = match($0, /\[run [0-9a-f]+\]$/) ? substr($0, RSTART + 5, RLENGTH - 6) : ""
    }
    END {exit !(n >= max && (last == "" || r == "" || last == r))}'
}
# Write on the unhealthy-box lines of a build which start of flynnosd they are
# from (sed -i renames a whole new file over the old one, so a full disk leaves
# the list as it was). A line that has its note keeps it.
stamp_run() {
  id=$(run_id)
  case "$id" in
    "" | *[!0-9a-f]*) ;;
    *) sudo sed -i "/^$1 [^ ]* unhealthy-box:/{/\[run [0-9a-f]*\]\$/!s/\$/ [run $id]/}" "$FAILED" \
      || err "could not note the flynnosd start in $FAILED" ;;
  esac
}
LEFT_SICK="$STATE_DIR/arcade-rollback-unhealthy" # -<sha>: an empty file, which even a full disk can take
bad_build() { # $1 = short sha, rest = why. Never try this build again by itself.
  b=$1
  shift
  add_failed "$b" "$*" || true
  err "error: $*"
  err "build $b is now listed in $FAILED and is not tried again by itself (FORCE=1, or delete its line, to retry)"
  journal "refused $b: $* (not retried)"
  exit 1
}

# "<sha> <epoch>" of the newest build this script would accept, so that Home
# Assistant can offer it (FT-1630). A newer build that is listed as failed is not
# offered: the line then names the installed build, with the failed one as a
# third word. World readable, replaced by rename, only when it changes. It is for
# show: a failed write is a note and never stops an update.
note_latest() { # $1 = sha, $2 = commit time, $3 = the newer build that failed, if any
  line="$1 $2${3:+ $3}"
  [ "$(cat "$LATEST" 2> /dev/null)" != "$line" ] || return 0
  if ! { printf '%s\n' "$line" | sudo tee "$LATEST.new" > /dev/null \
    && sudo chmod 0644 "$LATEST.new" && sudo mv -f -T "$LATEST.new" "$LATEST"; }; then
    sudo rm -f "$LATEST.new" 2> /dev/null || true
    err "note: could not write $LATEST, so Home Assistant may show an old state"
  fi
}

cleanup_leftovers() { for b in $BINS; do sudo rm -f "$BIN_DIR/.$b.new"; done; }
cleanup_leftovers # from an earlier interrupted run

# The short name for the manual: `gem` is a link to flynnos, which then acts as
# `flynnos gem` (it looks at the name it was started under). Cosmetic: it runs
# after the new build is proven healthy, and nothing in it can stop the update
# or need a rollback. It never hides another `gem` (RubyGems, on ARCADE or on
# root's PATH) and never replaces another program; if a real gem appears later,
# our link (only ours) is taken away. On a Mac `gem` belongs to Ruby: ARCADE only.
GEM_OTHER_DIRS=${GEM_OTHER_DIRS:-"/usr/bin /bin /usr/sbin /sbin /snap/bin"}
link_gem() {
  local ours=0 other="" d c
  [ "$(readlink "$BIN_DIR/gem" 2> /dev/null || true)" != flynnos ] || ours=1
  for d in $GEM_OTHER_DIRS; do
    if [ -e "$d/gem" ]; then
      other="$d/gem"
      break
    fi
  done
  if [ -z "$other" ]; then
    c=$(command -v gem 2> /dev/null || true)
    if [ -n "$c" ] && [ "$c" != "$BIN_DIR/gem" ]; then other=$c; fi
  fi
  if [ -n "$other" ]; then
    if [ "$ours" = 1 ]; then
      sudo rm -f "$BIN_DIR/gem" 2> /dev/null || true
      err "note: $other is another gem, so the short name gem was taken away (flynnos gem works)"
    else
      err "note: $other is another gem, so the short name gem was not linked (flynnos gem works)"
    fi
    return 0
  fi
  if [ "$ours" = 1 ]; then return 0; fi
  if [ -e "$BIN_DIR/gem" ] || [ -L "$BIN_DIR/gem" ]; then
    err "note: $BIN_DIR/gem is another program, so the short name gem was not linked (flynnos gem works)"
    return 0
  fi
  sudo rm -f "$BIN_DIR/.gem.new" 2> /dev/null || true
  if [ -e "$BIN_DIR/.gem.new" ] || [ -L "$BIN_DIR/.gem.new" ]; then
    err "note: $BIN_DIR/.gem.new is in the way, so the short name gem was not linked (flynnos gem works)"
    return 0
  fi
  if sudo ln -s flynnos "$BIN_DIR/.gem.new" 2> /dev/null && sudo mv -T "$BIN_DIR/.gem.new" "$BIN_DIR/gem" 2> /dev/null; then
    say "Linked $BIN_DIR/gem to flynnos (the manual: gem bug)"
  else
    sudo rm -f "$BIN_DIR/.gem.new" 2> /dev/null || true
    err "note: could not link $BIN_DIR/gem, so the short name gem is missing (flynnos gem works)"
  fi
  return 0
}

# A download retries inside the run (3 tries, backoff, 60 s at most) on any
# error, then tells a network failure (curl: DNS, connect, TLS, timeout, reset;
# HTTP 5xx or 429) from a real one (a 403, say; a 404 is publishing in progress,
# below). Unattended, a network failure
# is not a failed run: it writes one journal line and exits 0, and the next
# timer run tries again; only NET_FAIL_MAX in a row (6 = about half an hour)
# fail the unit, so the owner hears about a network that stays down.
NET_FAIL_MAX=${NET_FAIL_MAX:-30}
NET_FAILS="$STATE_DIR/arcade-netfail"
# Publishing in progress (see the top; the marker is $PUBLISHING).
PUBLISH_WAIT=${PUBLISH_WAIT:-900}
PUBLISH_GAP=${PUBLISH_GAP:-300}
OLDER="$STATE_DIR/arcade-older" # "<sha> <commit time>": the last build seen to be older
publishing() { # $1 = what was seen. Unattended only; ends the run.
  keep_publishing=1
  net_ok # GitHub answered
  ! read_only || fail_again "$READ_ONLY"
  now=$(date +%s)
  first="" last="" told=""
  if [ -r "$PUBLISHING" ]; then read -r first last told < "$PUBLISHING" || true; fi
  case "$first" in '' | *[!0-9]*) first="" ;; esac
  case "$last" in '' | *[!0-9]*) first="" ;; esac
  # not the same run of results: a long pause, or a clock that went back
  if [ -z "$first" ] || [ "$last" -gt "$now" ] || [ "$first" -gt "$last" ] || [ $((now - last)) -gt "$PUBLISH_GAP" ]; then
    first=$now told=""
  fi
  tell=0
  if [ "$told" != told ] && [ $((now - first)) -ge "$PUBLISH_WAIT" ]; then tell=1 told=told; fi
  printf '%s %s %s\n' "$first" "$now" "$told" | sudo tee "$PUBLISHING" > /dev/null || die "cannot write $PUBLISHING"
  [ "$tell" != 1 ] \
    || fail_again "publishing is stuck for $(((now - first) / 60)) minutes: $1. Nothing is installed; check the publish job of the arcade-build workflow on main"
  # not journal(): see net_down
  if [ "$told" = told ]; then
    printf 'flynnos-update: publishing still stuck (%s), already reported, will try next timer run\n' "$1" >&3
  else
    printf 'flynnos-update: publishing in progress (%s), will try next timer run\n' "$1" >&3
  fi
  exit 0
}
fetch() {
  code=$(curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
    --connect-timeout 15 --max-time 300 --retry 3 --retry-all-errors --retry-max-time 60 \
    -w '%{http_code}' -o "$1" "$2") && return 0
  rc=$?
  code=${code:-000}
  case "$rc" in
    6 | 7 | 18 | 28 | 35 | 52 | 55 | 56) net_down "curl exit $rc" ;;
    22)
      case "$code" in
        429 | 5??) net_down "HTTP $code" ;;
        404) [ "$AUTO" != 1 ] || publishing "${2##*/} is not in the release (HTTP 404)" ;;
      esac ;;
  esac
  die "download failed (curl exit $rc, HTTP $code): $2"
}
net_ok() { [ ! -e "$NET_FAILS" ] || sudo rm -f "$NET_FAILS"; } # the run got as far as it needed to
net_down() { # $1 = why. Unattended: count it, and only fail after NET_FAIL_MAX in a row.
  [ "$AUTO" = 1 ] || die "network unreachable ($1)"
  keep_publishing=1
  n=0
  if [ -r "$NET_FAILS" ]; then read -r n < "$NET_FAILS" || true; fi
  case "$n" in '' | *[!0-9]*) n=0 ;; esac
  n=$((n + 1))
  if [ "$n" -ge "$NET_FAIL_MAX" ]; then
    die "network unreachable for $n runs in a row ($1)"
  fi
  printf '%s\n' "$n" | sudo tee "$NET_FAILS" > /dev/null || die "cannot write $NET_FAILS"
  # not journal(): that would keep this run's output as $LOG and overwrite the last real one
  printf 'flynnos-update: network unreachable (%s), will try next timer run (%s of %s before an alert)\n' "$1" "$n" "$NET_FAIL_MAX" >&3
  exit 0
}

# The updater and the units are installed by hand, so a merged
# change to one is not live until somebody copies it. Say which ones differ from
# the copies in the verified build (FT-1620). Only says so. A file the build does
# not carry, or that is not installed here, is passed over. The Caddyfile is not
# compared: the live one is the template edited by hand, so it always differs.
report_drift() { # $1 = the unpacked build
  local new old a b
  for new in "$1"/host/arcade-update.sh "$1"/host/*.service "$1"/host/*.timer; do
    case "$new" in
      */arcade-update.sh) old=$UPDATER_PATH ;;
      *) old="$UNIT_DIR/${new##*/}" ;;
    esac
    [ -f "$new" ] && [ -f "$old" ] || continue
    a=$(sha256sum < "$new") || continue
    if ! b=$(sha256sum < "$old"); then
      err "note: cannot read $old, so it is not compared with build $build_sha"
      continue
    fi
    [ "$a" != "$b" ] || continue
    err "installed $old differs from build $build_sha: install it by hand, see deploy/arcade-update/README.md"
    journal "installed $old differs from build $build_sha: install it by hand, see deploy/arcade-update/README.md"
  done
}

wait_for() { # $@ = a command that succeeds when the service is right
  i=0
  while [ "$i" -lt "$STATUS_TRIES" ]; do
    "$@" && return 0
    i=$((i + 1)); sleep 2
  done
  return 1
}
plain_ok() { sudo systemctl is-active --quiet "$SERVICE" && "$BIN_DIR/flynnosd" status > /dev/null 2>&1; }
# The store takes no writes: `flynnosd status` fails then (exit 4). This only
# picks the words to say; it reads the health line, so an older flynnosd that
# still exits 0 is named too.
read_only() {
  case "$("$BIN_DIR/flynnosd" status 2> /dev/null || true)" in
    *'"status":"read_only"'*) return 0 ;;
  esac
  return 1
}
READ_ONLY="the store is READ-ONLY (a full disk, or a failed write); rolling back may not fix it: see the reason in flynnosd status, free disk space, then restart flynnosd"
running_is() { # $1 = the file the service's process must be running
  pid=$(systemctl show -p MainPID --value "$SERVICE")
  [ -n "$pid" ] && [ "$pid" != 0 ] || return 1
  [ "$(sudo sha256sum "/proc/$pid/exe" | cut -d' ' -f1)" = "$(sha256sum "$1" | cut -d' ' -f1)" ]
}
# The Portal as a browser reaches it: through Caddy, at PORTAL_URL (TLS and
# all). Skipped when PORTAL_URL is unset (a run by hand without it).
portal_get() { curl --proto '=https' --tlsv1.2 -fsS --max-time 5 --max-filesize 65536 "$PORTAL_URL$1"; }
portal_ok() { # $1 = the web build id Caddy and the daemon must serve ("" skips), $2 = the daemon version ("" skips)
  [ -n "$PORTAL_URL" ] || return 0
  body=$(portal_get /api/v1/health) || return 1
  case "$body" in *'"ok":true'*) ;; *) return 1 ;; esac
  body=$(portal_get /api/v1/build) || return 1
  if [ -n "$2" ]; then case "$body" in *"\"server\":\"flynnosd $2\""*) ;; *) return 1 ;; esac; fi
  if [ "$WEB" = 1 ] && [ -n "$1" ]; then
    case "$body" in *"\"web\":\"$1\""*) ;; *) return 1 ;; esac
    body=$(portal_get /build.json) || return 1
    case "$body" in *'"build_id"'*"\"$1\""*) ;; *) return 1 ;; esac
  fi
}
check_up() { # $1 = the new flynnosd, $2 = its version. One pass: is the service healthy and running the new files?
  sudo systemctl is-active --quiet "$SERVICE" || return 1
  out=$("$BIN_DIR/flynnosd" status 2> /dev/null) || return 1
  case "$out" in
    *"health:   disabled"*) ;; # no version in this output; the process check below still runs
    *) case "$out" in *"\"version\":\"$2\""*) ;; *) return 1 ;; esac ;;
  esac
  running_is "$1"
}
# MCP as an agent uses it: a short session with the installed flynnos-mcp, as
# the service user (the hub refuses any other), through a transient unit so this
# one needs no right to change user. It can only read. A subshell: a door that
# dies early must not stop the script with SIGPIPE.
mcp_ok() (
  trap '' PIPE
  d=$(mktemp -d "$work/mcp.XXXXXX") && mkfifo "$d/in" "$d/out" || exit 1
  # the fifos are this shell's own, so the redirects need no sudo
  # shellcheck disable=SC2024
  sudo timeout -k 2 "$MCP_TIMEOUT" systemd-run --quiet --pipe --wait --collect --uid=flynnos \
    -p RuntimeMaxSec="$MCP_TIMEOUT" "$BIN_DIR/flynnos-mcp" --data "$FLYNNOS_DATA" \
    --read-only true --allow-tools get --join < "$d/in" > "$d/out" 2> "$d/err" 3>&- 9<&- &
  exec 4> "$d/in" 5< "$d/out"
  send() { printf '%s\n' "$1" >&4; }
  answer() { # $1 = request id, $2 = text its result must hold
    while IFS= read -r -t "$MCP_TIMEOUT" line <&5; do
      case "$line" in *"\"id\":$1,"* | *"\"id\":$1}"*) ;; *) continue ;; esac
      case "$line" in *'"isError":true'*) return 1 ;; *'"result":'*"$2"*) return 0 ;; esac
      return 1
    done
    return 1
  }
  rc=1
  send '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"arcade-update","version":"1"}}}'
  if answer 1 ""; then
    send '{"jsonrpc":"2.0","method":"notifications/initialized"}'
    send '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
    if answer 2 '"name":"get"'; then
      send '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get","arguments":{"ids":["@system"]}}}'
      ! answer 3 "" || rc=0
    fi
  fi
  exec 4>&-
  wait
  [ "$rc" = 0 ] || head -c 500 "$d/err" >&2
  exit "$rc"
)
# three attempts, 28 s at the very most (3 x (MCP_TIMEOUT + 2) + 2 + 5)
mcp_up() { mcp_ok || { sleep 2; mcp_ok; } || { sleep 5; mcp_ok; }; }
mcp_good() { # required only when it worked before this update
  [ "$p_mcp" != 1 ] || mcp_up || { err "MCP does not answer (hello, tool list, one read)"; return 1; }
}
# The side units that ran before the update still run. The preview service is
# socket-activated, so it may also rest.
sides_ok() {
  for u in $p_sides; do
    case "$u $(systemctl is-active "$u.service" 2> /dev/null || true)" in
      *" active" | "flynnos-preview inactive") ;;
      *) return 1 ;;
    esac
  done
}
sides_good() { local STATUS_TRIES=5; wait_for sides_ok || { err "a side unit that ran before does not run now ($p_sides )"; return 1; }; }
current_web_id() { # the build id `current` names now, or nothing
  [ "$WEB" = 1 ] && [ -L "$WEB_ROOT/current" ] || return 0
  id=$(basename "$(readlink -e "$WEB_ROOT/current" 2> /dev/null || true)")
  case "$id" in *[!0-9a-f]*) return 0 ;; esac
  [ "${#id}" -ne 12 ] || printf '%s' "$id"
}

# A short Caddy blip must not roll back and list a good build: when only the
# Portal check failed, ask 3 more times, 10 s apart, before giving up.
# Against the unit's TimeoutStartSec=10min: a Portal that never answers costs
# three rounds of checks (new build, these 3, previous build), at most about
# 170 + 75 + 170 s even if each of a check's 3 requests takes its full 5 s,
# which leaves 3 minutes for the download and two restarts (seconds each on
# ARCADE). Restarts that take RESTART_TIMEOUT do not fit: systemd then stops the
# run, the TERM trap rolls back, and $PENDING lets the next run finish.
portal_again() {
  i=0
  while [ "$i" -lt 3 ]; do
    sleep 10
    portal_ok "$1" "$2" && return 0
    i=$((i + 1))
  done
  return 1
}
service_state() { systemctl is-active "$SERVICE" 2> /dev/null || true; }
settle() { # a start that is still going on (a boot, a restart that was cut off) gets its time, but not for ever
  t=0
  while [ "$(service_state)" = activating ] && [ "$t" -lt "$RESTART_TIMEOUT" ]; do sleep 2; t=$((t + 2)); done
}
# The unit has no start limit of its own, so a build that hangs before it is
# ready would block here until systemd kills this script. A crash loop may have
# used up systemd's start limit: reset-failed clears it.
restart_service() {
  sudo systemctl reset-failed "$SERVICE" 2> /dev/null || true
  sudo timeout -k 5 "$RESTART_TIMEOUT" systemctl restart "$SERVICE"
}
# The units next to flynnosd run the installed binaries from now: PERISCOPE, the
# offline resolver (off until configured) and the preview service (socket-
# activated; picks up the worker and library on its next start). Only notes.
restart_helpers() {
  for u in flynnos-periscope flynnos-resolver flynnos-preview; do
    if systemctl cat "$u.service" > /dev/null 2>&1; then
      sudo timeout -k 5 60 systemctl try-restart "$u.service" || err "note: $u.service did not restart"
    fi
  done
}
# The web build goes live with the new binaries: the `current` link flips by
# renaming a new link over it, so Caddy never sees a missing or half link.
flip_web() { # $1 = the folder `current` should name
  sudo ln -sfn "$1" "$WEB_ROOT/.current.new" && sudo mv -T "$WEB_ROOT/.current.new" "$WEB_ROOT/current"
}

# The update in progress, kept in $PENDING as key=value lines.
p_sha="" p_epoch="" p_ver="" p_web_id="" # what goes in
p_undo=prev  # the suffix of the copies to go back to: prev, or undo (an unhealthy install)
p_saved=""   # binaries that have such a copy
p_fresh=""   # binaries this machine did not have before: undoing removes them
p_lib=0      # 1: libpdfium.so has a copy too
p_web=""     # what `current` named (none: there was no link; empty: the web app is not part of this)
p_placed=0   # 1: every new file is in place
p_listed=0   # 1: undoing has begun
p_done=0     # 1: proven healthy, only the bookkeeping is left
p_mcp=0      # 1: the MCP check worked before the update, so it must work after
p_sides=""   # the side units that ran before the update
write_pending() { # on disk, copies included, before the first file is replaced
  printf '%s\n' "sha=$p_sha" "epoch=$p_epoch" "ver=$p_ver" "web_id=$p_web_id" "undo=$p_undo" \
    "saved=$p_saved" "fresh=$p_fresh" "lib=$p_lib" "web=$p_web" \
    "mcp=$p_mcp" "sides=$p_sides" | sudo tee "$PENDING.new" > /dev/null
  sudo sync
  sudo mv -f "$PENDING.new" "$PENDING"
  sudo sync
}
read_pending() {
  while IFS='=' read -r k v; do
    case "$k" in
      sha) p_sha=$v ;; epoch) p_epoch=$v ;; ver) p_ver=$v ;; web_id) p_web_id=$v ;; undo) p_undo=$v ;;
      saved) p_saved=$v ;; fresh) p_fresh=$v ;; lib) p_lib=$v ;; web) p_web=$v ;;
      mcp) p_mcp=$v ;; sides) p_sides=$v ;;
      placed) p_placed=$v ;; listed) p_listed=$v ;; done) p_done=$v ;;
    esac
  done < "$PENDING"
}
commit_update() { # the new build is proven healthy: nothing to undo from here on
  installing=0
  # $PENDING goes last: a cut before that is finished by the next run, so the
  # build is never installed a second time (over the .prev copies)
  echo "done=1" | sudo tee -a "$PENDING" > /dev/null
  sudo sync
  printf '%s %s\n' "$p_sha" "$p_epoch" | sudo tee "$STATE_DIR/arcade-build" > /dev/null
  sudo sync
  sudo rm -f "$PENDING"
  sudo rm -f "$LEFT_SICK"-* || true # about an install that is gone now
}
put_back() { # $1 = folder, $2 = file
  # a full disk has no room for a copy: then the kept file itself is linked in
  { sudo cp -p "$1/$2.$p_undo" "$1/.$2.new" || sudo ln -f "$1/$2.$p_undo" "$1/.$2.new"; } \
    && sudo mv -f "$1/.$2.new" "$1/$2"
}
undo_step() { "$@" || { undo_bad=1; err "this step of the rollback failed: $*"; }; }
# Did flynnosd, since $1 (epoch seconds), refuse the ledger over records it
# cannot read? These are its own start errors. Only picks the words to say: no
# journal line is printed, and a journal that cannot be read says nothing.
# (no grep -q: journalctl must be read to its end, or pipefail sees it fail)
refused_ledger() {
  sudo journalctl --namespace=flynnos -u "$SERVICE" --since "@$1" -o cat --no-pager 2> /dev/null \
    | grep -E 'ledger does not read:|records this version cannot read|the ledger is not usable:' > /dev/null
}
# Put everything back as it was before the update. Nothing in here stops it half
# way: no failing step, no signal. The caller exits 1 after it.
undo_update() { # $1 = why, for the failed list
  set +e
  trap '' TERM INT HUP PIPE
  installing=0
  undo_bad=0
  # first of all: never install this build again by itself (else the timer
  # would install it and roll it back every minute)
  if [ "$p_listed" != 1 ]; then
    add_failed "$p_sha" "$1"
    echo "listed=1" | sudo tee -a "$PENDING" > /dev/null
  fi
  if [ -z "$p_saved" ]; then
    err "No previous binaries to roll back to; check: sudo journalctl --namespace=flynnos -u $SERVICE"
    journal "update to $p_sha failed and there was nothing to roll back to: check sudo journalctl --namespace=flynnos -u $SERVICE"
    sudo rm -f "$PENDING"
    return 0
  fi
  err "Rolling back to the previous binaries and web build"
  for b in $p_saved; do undo_step put_back "$BIN_DIR" "$b"; done
  for b in $p_fresh; do undo_step sudo rm -f "$BIN_DIR/$b"; done
  [ "$p_lib" != 1 ] || undo_step put_back "$LIB_DIR" libpdfium.so
  # the web app goes back with the daemon, so the two never drift apart
  case "$p_web" in
    "") ;;
    none) [ ! -L "$WEB_ROOT/current" ] || undo_step sudo rm -f "$WEB_ROOT/current" ;;
    *) undo_step flip_web "$p_web" ;;
  esac
  rollback_ok=0
  since=$(date +%s)
  if plain_ok && running_is "$BIN_DIR/flynnosd"; then
    rollback_ok=1 # stopped before the restart: the old one never went away
  elif restart_service && wait_for plain_ok && running_is "$BIN_DIR/flynnosd"; then
    rollback_ok=1
  fi
  restart_helpers
  # one that the new build left dead is not helped by try-restart
  for u in $p_sides; do
    if ! systemctl is-active --quiet "$u.service"; then
      sudo systemctl reset-failed "$u.service" 2> /dev/null
      sudo timeout -k 5 20 systemctl restart "$u.service" || err "note: $u.service did not restart"
    fi
  done
  # the Portal does not answer with the previous build either: it broke during
  # the update, so this build is tried again when the box is healthy
  case "$1" in
    "rolled back:"*)
      if [ "$rollback_ok" = 1 ] && [ "$undo_bad" = 0 ] && ! wait_for portal_ok "$(current_web_id)" ""; then
        err "the Portal through Caddy ($PORTAL_URL) does not answer with the previous build either"
        sudo sed -i "s/^\($p_sha [^ ]*\) rolled back:.*/\1 unhealthy-box: the Portal through Caddy broke during the update/" "$FAILED"
      fi ;;
  esac
  sudo sync
  if [ "$undo_bad" = 1 ]; then
    err "The rollback is not complete (see above); the next run tries again"
    journal "rollback of $p_sha is NOT COMPLETE (flynnosd healthy: $rollback_ok; see $LOG); the next run tries again"
    return 0
  fi
  sudo rm -f "$PENDING"
  [ "$rollback_ok" = 1 ] || sudo touch "$LEFT_SICK-$p_sha" || err "could not note the unhealthy rollback in $STATE_DIR"
  # read-only with the previous build too: the box, not this build, so it is
  # listed as for any unhealthy box and tried again once the box is healthy
  if read_only; then
    sudo sed -i "s/^\($p_sha [^ ]*\) \(rolled back\|interrupted\):.*/\1 unhealthy-box: the store is read-only after the rollback too/" "$FAILED" \
      || err "could not relist $p_sha in $FAILED"
    err "WARNING: after the rollback $READ_ONLY"
    journal "WARNING: after the rollback of $p_sha $READ_ONLY"
  fi
  stamp_run "$p_sha" # which start of flynnosd this try left behind
  capped=""
  n=$(sick_tries "$p_sha")
  [ "$n" -lt "$SICK_TRIES" ] \
    || capped="; that was try $n of $SICK_TRIES on an unhealthy box: not tried again until a newer build or a restart of $SERVICE"
  if [ "$rollback_ok" = 1 ]; then
    err "Rolled back; the previous version is running"
    why=${1#rolled back: }
    journal "rolled back $p_sha: ${why#soft-fail: }; the previous build is running$capped"
  else
    err "Rollback also failed; check: sudo journalctl --namespace=flynnos -u $SERVICE"
    journal "rollback FAILED for $p_sha: the previous files are back but not healthy; check sudo journalctl --namespace=flynnos -u $SERVICE$capped"
    if refused_ledger "$since"; then
      err "THE PREVIOUS BUILD CANNOT READ NEWER RECORDS IN THE LEDGER (most likely written by build $p_sha), so it does not start."
      err "The ledger was NOT changed: do not cut, edit or delete it. This update took NO safety copy."
      err "Go forward to a build that reads it: a newer one installs by itself; FORCE=1, by hand, tries $p_sha again."
      journal "the previous build CANNOT READ newer records in the ledger (from $p_sha?); ledger NOT changed, no safety copy taken; go forward to a build that reads it"
    fi
  fi
}

# An update that was cut off (a power cut, kill -9): finish it or undo it first.
if [ -e "$PENDING" ]; then
  if [ "$AUTO" = 1 ] && [ "$(service_state)" = inactive ]; then
    fail_again "an interrupted update is waiting, but $SERVICE is STOPPED; nothing changed (start it, and the next run finishes or undoes the update)"
  fi
  read_pending
  [ -n "$p_sha" ] || die "$PENDING cannot be read; check the installed files, then delete it"
  err "the update to $p_sha was interrupted"
  settle
  why="interrupted: a run was cut off half way"
  keep=$p_done
  if [ "$keep" != 1 ] && [ "$p_placed" = 1 ] && [ "$p_listed" != 1 ] \
    && wait_for check_up "$BIN_DIR/flynnosd" "$p_ver" && wait_for portal_ok "$p_web_id" "$p_ver"; then
    if mcp_good; then keep=1; else why=$(soft_why "the MCP check"); fi
  fi
  if [ "$keep" = 1 ]; then
    commit_update
    say "It is complete and healthy: build $p_sha stays"
    journal "installed $p_sha (flynnosd $p_ver): finished an interrupted update"
  else
    undo_update "$why"
    exit 1
  fi
fi

old_epoch=0
old_sha=none
if [ -r "$STATE_DIR/arcade-build" ]; then read -r old_sha old_epoch < "$STATE_DIR/arcade-build" || true; fi
case "$old_epoch" in '' | *[!0-9]*) old_epoch=0 ;; esac

say "Downloading $TAG from $REPO"
fetch "$work/SHA256SUMS" "$BASE/SHA256SUMS"
tarball=$(awk 'NF==2 && $2 ~ /^flynnos-aarch64-linux-[0-9a-f]+\.tar\.gz$/ {print $2}' "$work/SHA256SUMS")
[ "$(printf '%s\n' "$tarball" | grep -c .)" -eq 1 ] || die "SHA256SUMS must name exactly one tarball"
[ "$(grep -c . "$work/SHA256SUMS")" -eq 1 ] || die "SHA256SUMS must hold exactly one line"
topdir=${tarball%.tar.gz}
# the short sha in the name is the build (VERSION in the tarball must agree)
build_sha=${topdir#flynnos-aarch64-linux-}

# Nothing to install. Unattended, a read-only store still fails the run.
quiet_exit() {
  [ "$AUTO" != 1 ] || ! read_only || fail_again "$READ_ONLY"
  exit 0
}

# The cheap check: the few bytes of SHA256SUMS say whether there is anything to do.
if [ "$FORCE" != 1 ]; then
  if [ "$build_sha" = "$old_sha" ]; then
    net_ok
    note_latest "$old_sha" "$old_epoch"
    [ "$AUTO" = 1 ] || say "Already up to date ($build_sha). FORCE=1 reinstalls."
    quiet_exit
  fi
  if is_failed "$build_sha"; then
    net_ok
    note_latest "$old_sha" "$old_epoch" "$build_sha"
    if [ "$AUTO" = 1 ]; then
      # the rollback left the box unhealthy: keep saying so until it is well
      if [ -e "$LEFT_SICK-$build_sha" ] && [ "$(service_state)" != activating ] \
        && ! { plain_ok && running_is "$BIN_DIR/flynnosd" && wait_for portal_ok "$(current_web_id)" ""; }; then
        fail_again "the install is NOT HEALTHY after the rollback of $build_sha; waiting for a newer build or a repair by hand"
      fi
      quiet_exit
    fi
    die "build $build_sha failed or was rolled back before (see $FAILED); FORCE=1 tries it again"
  fi
fi

# A build an earlier run downloaded and found older: not downloaded again. The
# times are compared, so after a rollback by hand it no longer counts as older.
if [ "$AUTO" = 1 ] && [ -r "$OLDER" ]; then
  o_sha="" o_epoch=""
  read -r o_sha o_epoch < "$OLDER" || true
  case "$o_epoch" in '' | *[!0-9]*) o_sha="" ;; esac
  [ "$o_sha" != "$build_sha" ] || [ "$o_epoch" -ge "$old_epoch" ] \
    || publishing "the release names build $build_sha, older than the installed $old_sha"
fi

# Unattended: is the install healthy now, through Caddy too? If not, a newer build
# still goes in (a fix can only arrive that way), but never quietly, and a
# rollback then does not blame that build for good.
sick=0
if [ "$AUTO" = 1 ]; then
  if [ "$(service_state)" = inactive ]; then
    # somebody stopped it (restoring the data, say): not ours to start
    fail_again "$SERVICE is STOPPED, so build $build_sha waits; nothing changed (start it to go on)"
  fi
  settle
  ro=""
  ! read_only || ro=$READ_ONLY # an older flynnosd exits 0 on a read-only store
  if [ -n "$ro" ] || ! { plain_ok && running_is "$BIN_DIR/flynnosd" && wait_for portal_ok "$(current_web_id)" ""; }; then
    sick=1
    if is_waiting "$build_sha"; then
      fail_again "the running install is NOT HEALTHY and build $build_sha did not fix it (rolled back); waiting for a newer build or a repair by hand${ro:+; $ro}"
    fi
    [ -z "$ro" ] || { err "WARNING: $ro"; journal "WARNING: $ro"; }
    err "WARNING: the running install is not healthy (systemd, flynnosd status, the running file, or the Portal through Caddy at $PORTAL_URL)"
    journal "WARNING: the running install is NOT HEALTHY (local or through Caddy at PORTAL_URL); trying the newer build $build_sha"
  fi
fi

# a healthy box, but this build has used its tries
if [ "$FORCE" != 1 ] && [ "$sick" = 0 ] && sick_capped "$build_sha"; then
  net_ok
  # a note that a full disk kept from being written is written now, so that the
  # next restart is seen as one
  stamp_run "$build_sha"
  why="build $build_sha was rolled back $(sick_tries "$build_sha") times with the box unhealthy: NOT INSTALLED, the previous build stays; waiting for a newer build or a restart of $SERVICE (sudo systemctl restart $SERVICE gives one more try)"
  [ "$AUTO" != 1 ] || fail_again "$why"
  die "$why"
fi

fetch "$work/$tarball" "$BASE/$tarball"
net_ok

say "Verifying checksum"
if ! (cd "$work" && sha256sum -c SHA256SUMS); then
  # a rerun of the build replaces both files one after the other; fetch both
  # again once before calling the build bad
  sleep 30
  fetch "$work/SHA256SUMS" "$BASE/SHA256SUMS"
  if [ "$(awk 'NF==2 {print $2}' "$work/SHA256SUMS")" != "$tarball" ]; then
    [ "$AUTO" != 1 ] || publishing "the release changed during the download"
    die "the release changed during the download; try again"
  fi
  fetch "$work/$tarball" "$BASE/$tarball"
  (cd "$work" && sha256sum -c SHA256SUMS) || bad_build "$build_sha" "checksum mismatch"
fi

if command -v gh > /dev/null && gh attestation verify --help > /dev/null 2>&1; then
  say "Verifying attestation"
  for f in "$tarball" SHA256SUMS; do
    # Unattended (the token is known to be there): three tries. Then the build
    # is listed only when gh read an attestation and it does not match. Every
    # other failure (the API, the network, the token, Sigstore's trust root, an
    # attestation that is not there yet) installs nothing and lists nothing. By
    # hand a failure only stops the run: a missing login must not list a build.
    if [ "$AUTO" = 1 ]; then
      n=0
      until gh attestation verify "$work/$f" --repo "$REPO" \
        --signer-workflow "$SIGNER_WORKFLOW" --source-ref refs/heads/main > /dev/null 2> "$work/attest.err"; do
        cat "$work/attest.err" >&2
        n=$((n + 1))
        if [ "$n" -ge 3 ]; then
          # gh's words for a signature or signer that does not match
          grep -qE 'verifying with issuer|expected [A-Za-z]+ to be [^ ]+, got' "$work/attest.err" \
            || die "attestation could not be checked for $f (build $build_sha is not installed and not listed; it is tried again next run)"
          bad_build "$build_sha" "attestation check failed for $f"
        fi
        sleep 20
      done
    else
      gh attestation verify "$work/$f" --repo "$REPO" \
        --signer-workflow "$SIGNER_WORKFLOW" --source-ref refs/heads/main > /dev/null \
        || die "attestation check failed for $f (gh needs a login or GH_TOKEN)"
    fi
  done
elif [ "$REQUIRE_ATTESTATION" = 1 ]; then
  die "gh is not installed, so the attestation cannot be checked (install gh, or set REQUIRE_ATTESTATION=0 to accept the checksum alone)"
else
  err "warning: gh not found, so only the checksum was checked (it comes from the same release)."
fi
# nothing after this needs the token (the new binaries never see it, nor
# where systemd keeps the credential)
unset GH_TOKEN CREDENTIALS_DIRECTORY

# Check the archive before unpacking it.
listing=$(tar -tzf "$work/$tarball") || bad_build "$build_sha" "cannot read the tarball"
while IFS= read -r p; do
  case "$p" in
    /* | .. | ../* | */.. | */../*) bad_build "$build_sha" "unsafe path in the tarball: $p" ;;
  esac
  case "$p" in
    "$topdir" | "$topdir"/*) ;;
    *) bad_build "$build_sha" "unexpected path in the tarball (not under $topdir/): $p" ;;
  esac
done <<< "$listing"
kinds=$(tar -tvzf "$work/$tarball" | cut -c1 | sort -u | tr -d '\n')
case "$kinds" in *[!-d]*) bad_build "$build_sha" "the tarball holds something other than files and directories" ;; esac
mkdir "$work/x"
tar -xzf "$work/$tarball" -C "$work/x" --no-same-owner
src="$work/x/$topdir"
[ -d "$src" ] && [ ! -L "$src" ] || bad_build "$build_sha" "unexpected tarball layout"
# Never go back in time without FORCE=1. Asked first: an older build may fail a
# newer check (a moved pin), and that is no reason to refuse it for good.
new_sha="" new_epoch=""
if [ -f "$src/VERSION" ]; then read -r new_sha new_epoch < "$src/VERSION" || true; fi
case "$new_epoch" in '' | *[!0-9]*) new_epoch="" ;; esac
if [ "$FORCE" != 1 ] && [ "$new_sha" = "$build_sha" ] && [ -n "$new_epoch" ] && [ "$new_epoch" -lt "$old_epoch" ]; then
  [ "$AUTO" = 1 ] || die "refusing a downgrade (installed build $old_sha is newer than $build_sha); FORCE=1 overrides"
  printf '%s %s\n' "$new_sha" "$new_epoch" | sudo tee "$OLDER" > /dev/null || die "cannot write $OLDER"
  publishing "the release names build $build_sha, older than the installed $old_sha"
fi
# a build older than the offline resolver does not ship it, and the nightly copy
# is being dropped (FT-1784): leave a binary that is not there out of every list
# below (check, .prev copy, install, rollback) and carry on
for b in flynnos-resolver tentacle-fleet flynnos-copy; do
  if [ ! -e "$src/$b" ]; then
    err "note: $b is not in this build; the installed one (if any) is left as it is"
    kept=""
    for k in $BINS; do [ "$k" = "$b" ] || kept="$kept $k"; done
    BINS=${kept# }
  fi
done
for b in $BINS VERSION libpdfium.so PDFIUM.sha256; do
  [ -f "$src/$b" ] && [ ! -L "$src/$b" ] || bad_build "$build_sha" "$b is missing or not a regular file in the tarball"
done
for b in $BINS; do chmod 0755 "$src/$b"; done
# the Portal web app: a plain tree of regular files with a build id
web_id=""
if [ "$WEB" = 1 ]; then
  [ -d "$src/web" ] && [ ! -L "$src/web" ] || bad_build "$build_sha" "web/ is missing from the tarball (WEB=0 skips the web app)"
  for f in index.html build.json; do
    [ -f "$src/web/$f" ] && [ ! -L "$src/web/$f" ] || bad_build "$build_sha" "web/$f is missing or not a regular file in the tarball"
  done
  # a build id is exactly the 12-hex commit prefix CI names the build with;
  # nothing else (`current`, `previous`, `trial`, `placeholder`...) can be one
  web_id=$(sed -n 's/.*"build_id"[[:space:]]*:[[:space:]]*"\([0-9a-f]\{12\}\)".*/\1/p' "$src/web/build.json")
  [ -n "$web_id" ] || bad_build "$build_sha" "web/build.json has no usable build_id (12 hex digits)"
  [ "$WEB_KEEP" -ge 2 ] 2> /dev/null || die "WEB_KEEP must be a number, 2 or more"
  [ -d "$WEB_ROOT" ] && [ ! -L "$WEB_ROOT" ] || die "$WEB_ROOT does not exist or is a link (create it, or WEB=0)"
  # Caddy serves from here as root's files: only root may be able to put
  # something in it, so a build cannot be swapped under the updater.
  web_owner=$(stat -c '%u' "$WEB_ROOT") || die "cannot read $WEB_ROOT"
  web_mode=$(stat -c '%a' "$WEB_ROOT") || die "cannot read $WEB_ROOT"
  [ "$web_owner" = 0 ] || die "$WEB_ROOT must be owned by root (it is uid $web_owner)"
  [ $((0$web_mode & 0022)) -eq 0 ] || die "$WEB_ROOT must not be writable by group or others (mode $web_mode)"
  # the real path, to compare what `current` names against
  web_root_real=$(readlink -e "$WEB_ROOT") || die "cannot resolve $WEB_ROOT"
fi

# libpdfium: the pinned build only, whatever the tarball's own file says
# (a moved pin usually means this script is old: say what differs before refusing)
[ "$(sha256sum "$src/libpdfium.so" | cut -d' ' -f1)" = "$PDFIUM_SO_SHA256" ] \
  || { report_drift "$src" || true; bad_build "$build_sha" "libpdfium.so in the tarball is not the pinned build"; }
(cd "$src" && sha256sum -c PDFIUM.sha256 > /dev/null) || bad_build "$build_sha" "PDFIUM.sha256 does not match libpdfium.so"

# Run the new binary before touching BIN_DIR.
# the nightly copy, if the build has one, must parse its settings format on this
# machine (no key, no network)
if [ -f "$src/flynnos-copy" ]; then
  printf '[copy]\nmode = "verify"\n' > "$work/copy-check.toml"
  "$src/flynnos-copy" check-config --parse-only --config "$work/copy-check.toml" > /dev/null \
    || bad_build "$build_sha" "the new flynnos-copy does not run on this machine"
fi
# the config CLI (flynnos apply) must run here too
"$src/flynnos" version > /dev/null || bad_build "$build_sha" "the new flynnos does not run on this machine"
"$src/flynnos-mcp" --help > /dev/null || bad_build "$build_sha" "the new flynnos-mcp does not run on this machine"
new_out=$("$src/flynnosd" version) || bad_build "$build_sha" "the new flynnosd does not run on this machine"
new_ver=${new_out#flynnosd }
[ -n "$new_ver" ] && [ "$new_ver" != "$new_out" ] || bad_build "$build_sha" "unexpected output from the new flynnosd: $new_out"
read -r new_sha new_epoch < "$src/VERSION" || true
case "$new_epoch" in '' | *[!0-9]*) bad_build "$build_sha" "bad VERSION file in the tarball" ;; esac
[ "$new_sha" = "$build_sha" ] || bad_build "$build_sha" "VERSION names build $new_sha, the file name says $build_sha"
# verified and not older: offered from here on, whether or not the install works
# out (a build that ends up listed as failed is taken back by the next run)
note_latest "$new_sha" "$new_epoch"

if [ "$FORCE" != 1 ]; then
  [ "$new_sha" != "$old_sha" ] || { say "Already up to date ($new_sha, flynnosd $new_ver). FORCE=1 reinstalls."; exit 0; }
fi

# The web build: copy it to its own folder first (nothing uses it yet). A build
# id is a commit, so a folder that is already there holds the same files.
old_web=""
if [ "$WEB" = 1 ]; then
  # the folder `current` names now, to go back to if the update fails. On a
  # first install there is none (or a dangling link): then there is nothing to
  # go back to, and never `current` or `previous` themselves (a link to a link
  # would loop).
  old_web=""
  if [ -L "$WEB_ROOT/current" ]; then
    old_web=$(readlink -e "$WEB_ROOT/current" 2> /dev/null || true)
  fi
  case "$old_web" in
    "$web_root_real/current" | "$web_root_real/current"/* | "$web_root_real/previous" | "$web_root_real/previous"/*) old_web="" ;;
  esac
  case "$old_web" in "$web_root_real"/*) ;; *) old_web="" ;; esac
  if [ -d "$WEB_ROOT/$web_id" ]; then
    say "Web build $web_id is already installed"
  else
    tmp="$WEB_ROOT/.new-$web_id"
    sudo rm -rf "$tmp"
    sudo mkdir "$tmp"
    sudo cp -R "$src/web/." "$tmp/"
    sudo chown -R root:root "$tmp"
    sudo find "$tmp" -type d -exec chmod 0755 {} +
    sudo find "$tmp" -type f -exec chmod 0644 {} +
    sudo mv -T "$tmp" "$WEB_ROOT/$web_id"
    say "Installed web build $web_id to $WEB_ROOT/$web_id"
  fi
fi

# Copies to go back to. .prev is only ever an install that works right now; an
# unhealthy one is copied to .undo instead (removed again after this run), so
# .prev stays the last good one.
CORE="flynnosd flynnos-mcp"
have_current=1
for b in $CORE; do [ -f "$BIN_DIR/$b" ] || have_current=0; done
# (sick: a check at the start of this run failed, the Portal through Caddy included)
if [ "$have_current" = 1 ] && { [ "$sick" = 1 ] || ! { plain_ok && running_is "$BIN_DIR/flynnosd"; }; }; then
  err "note: the current install is not healthy, so $BIN_DIR/*.prev is left as it was"
  p_undo=undo
  sick=1
elif [ "$have_current" = 1 ] && [ "$AUTO" != 1 ] && ! wait_for portal_ok "$(current_web_id)" ""; then
  # A run by hand has had no Portal check yet. Only .prev is spared: the side
  # units and MCP are still required of the new build.
  err "note: the Portal through Caddy does not answer, so $BIN_DIR/*.prev is left as it was"
  p_undo=undo
fi
p_sha=$new_sha p_epoch=$new_epoch p_ver=$new_ver p_web_id=$web_id
for b in $BINS; do
  if [ ! -f "$BIN_DIR/$b" ]; then
    p_fresh="$p_fresh $b"
  elif [ "$have_current" = 1 ]; then
    p_saved="$p_saved $b"
    sudo cp -p "$BIN_DIR/$b" "$BIN_DIR/.$b.new"
  fi
done
for b in $p_saved; do sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b.$p_undo"; done
if [ -f "$LIB_DIR/libpdfium.so" ]; then
  sudo cp -p "$LIB_DIR/libpdfium.so" "$LIB_DIR/.libpdfium.so.new"
  sudo mv -f "$LIB_DIR/.libpdfium.so.new" "$LIB_DIR/libpdfium.so.$p_undo"
  p_lib=1
fi
if [ "$WEB" = 1 ]; then
  p_web=${old_web:-$(readlink "$WEB_ROOT/current" 2> /dev/null || echo none)}
fi

# What works now must work after. Nothing new is asked of an unhealthy install.
mcp_skipped=0
if [ "$sick" = 0 ] && [ "$have_current" = 1 ]; then
  for u in flynnos-periscope flynnos-resolver flynnos-preview; do
    ! systemctl is-active --quiet "$u.service" || p_sides="$p_sides $u"
  done
  if mcp_up; then
    p_mcp=1
  else
    mcp_skipped=1
    err "WARNING: the MCP check does not work on the installed build, so this update is not checked through MCP"
  fi
fi

# A retry of a soft-failed build asks for what its earlier tries asked for, even if
# the check just before it fails: else the second try would pass unchecked.
for n in $(soft_needs "$p_sha"); do
  if [ "$n" = mcp ]; then
    p_mcp=1 mcp_skipped=0
  else
    case " $p_sides " in *" $n "*) ;; *) p_sides="$p_sides $n" ;; esac
  fi
done

# everything that needs disk space comes before the first replaced file
for b in $BINS; do sudo install -m 0755 "$src/$b" "$BIN_DIR/.$b.new"; done
sudo install -d -m 0755 -o root -g root "$LIB_DIR"
sudo install -m 0644 -o root -g root "$src/libpdfium.so" "$LIB_DIR/.libpdfium.so.new"
write_pending
installing=1 # from here every way out goes through commit_update or undo_update
for b in $BINS; do sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b"; done
sudo mv -f "$LIB_DIR/.libpdfium.so.new" "$LIB_DIR/libpdfium.so"
if [ "$WEB" = 1 ]; then
  flip_web "$WEB_ROOT/$web_id"
  if [ -n "$old_web" ] && [ "$old_web" != "$WEB_ROOT/$web_id" ] && [ -d "$old_web" ]; then
    sudo ln -sfn "$old_web" "$WEB_ROOT/.previous.new"
    sudo mv -T "$WEB_ROOT/.previous.new" "$WEB_ROOT/previous"
  fi
fi
sudo sync
echo "placed=1" | sudo tee -a "$PENDING" > /dev/null
restart_helpers
systemctl cat flynnos-preview.service > /dev/null 2>&1 \
  || err "note: the preview units are not installed yet; run: sudo $BIN_DIR/flynnosd install"

say "Restarting $SERVICE"
web_ok() { [ "$WEB" != 1 ] || [ -f "$WEB_ROOT/current/index.html" ]; }
# then the Portal as a browser sees it, through Caddy (when PORTAL_URL is set):
# both the daemon and Caddy must serve this build's web app
up=0
soft="" # set when every other check passed and only this one did not
if restart_service && wait_for check_up "$src/flynnosd" "$new_ver" && web_ok \
  && { wait_for portal_ok "$web_id" "$new_ver" \
    || { portal_again "$web_id" "$new_ver" && wait_for check_up "$src/flynnosd" "$new_ver"; } || { err "the Portal through Caddy ($PORTAL_URL) does not serve this build"; false; }; }; then
  up=1
  if ! sides_good; then soft="the side unit check"; elif ! mcp_good; then soft="the MCP check"; fi
fi
if [ "$up" = 1 ] && [ -z "$soft" ]; then
  commit_update
  say "OK: $SERVICE is up and running the new binary"
else
  err "the update did not come up cleanly"
  if [ -z "$soft" ] && read_only; then
    err "with the new build $READ_ONLY"
    journal "$p_sha did not come up: $READ_ONLY"
  fi
  if [ -n "$soft" ]; then
    undo_update "$(soft_why "$soft")"
  elif [ "$sick" = 1 ]; then
    undo_update "unhealthy-box: it did not come up, but the install was not healthy before it either"
  else
    undo_update "rolled back: it did not come up (local or through Caddy)"
  fi
  exit 1
fi

link_gem || true

# keep the newest WEB_KEEP builds, plus whatever `current` and `previous` name
if [ "$WEB" = 1 ]; then
  keep_a=$(readlink -e "$WEB_ROOT/current" 2> /dev/null || true)
  keep_b=$(readlink -e "$WEB_ROOT/previous" 2> /dev/null || true)
  n=0
  for d in $(cd "$WEB_ROOT" && ls -1t); do
    # only folders named exactly like a build id (12 hex digits); never
    # `trial`, `placeholder`, links, dot files or anything else
    [ "${#d}" -eq 12 ] || continue
    case "$d" in *[!0-9a-f]*) continue ;; esac
    [ -d "$WEB_ROOT/$d" ] && [ ! -L "$WEB_ROOT/$d" ] || continue
    n=$((n + 1))
    [ "$n" -gt "$WEB_KEEP" ] || continue
    full=$(readlink -e "$WEB_ROOT/$d")
    [ "$full" != "$keep_a" ] && [ "$full" != "$keep_b" ] || continue
    sudo rm -rf "$WEB_ROOT/$d"
    say "Removed old web build $d"
  done
fi

[ "$WEB" != 1 ] || say "Portal web build now served: $web_id (previous kept for rollback)"
say "Running now: $("$BIN_DIR/flynnosd" version) (build $new_sha). flynnos-mcp sessions already open keep the old binary until restarted."
journal "installed $new_sha (flynnosd $new_ver${web_id:+, web $web_id}); checked locally${PORTAL_URL:+ and through Caddy}$([ "$sick" = 0 ] || echo "; the install before it was NOT healthy")$([ "$mcp_skipped" = 0 ] || echo "; MCP NOT checked (the check did not work before the update)")"
report_drift "$src" || true
# The TV app (FT-773): a new build may carry a new TV app. The TV updater is its
# own unit (it runs as the user that keeps the signing key); starting it is
# best effort and never part of this update's result.
if systemctl cat flynnos-tv-update.service > /dev/null 2>&1; then
  sudo systemctl start --no-block flynnos-tv-update.service || err "note: flynnos-tv-update.service did not start"
fi
say "Previews: after a first install of the preview units (sudo $BIN_DIR/flynnosd install), check them with scripts/arcade-preview-smoke.sh --unit"
