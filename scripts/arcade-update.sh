#!/usr/bin/env bash
# Update flynnosd, flynnos-mcp, the config CLI (flynnos), the nightly copy (flynnos-copy), the preview worker
# and service (flynnos-preview, flynnos-previewd) and the pinned libpdfium on ARCADE from the rolling
# `arcade-latest` release.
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
#      version the daemon reports, and that the running process is the new file;
#      on any failure puts the .prev binaries back, restarts, and exits 1
#   6. prints the version now running
#
# The Portal web app (web/ in the tarball) is part of the same release, so the
# UI and the API switch together:
#   - it is installed to WEB_ROOT/<build id>/ (root-owned, 0755/0644, so the
#     caddy user can read it), never over a build that is in use;
#   - the `current` link flips to it atomically (rename of a new link), just
#     before flynnosd restarts; `previous` keeps the build it replaced;
#   - if the update does not come up, `current` flips back to the old build
#     together with the .prev binaries;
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
# Environment (all optional):
#   REPO=PlotNode-Field-Robotics/flynnos   TAG=arcade-latest
#   BIN_DIR=/usr/local/bin   SERVICE=flynnosd   LIB_DIR=/usr/local/lib/flynnos
#   STATE_DIR=/usr/local/share/flynnos      (remembers the installed build time)
#   REQUIRE_ATTESTATION=1   FORCE=0 (allow a downgrade or a reinstall)
#   STATUS_TRIES=10   (one try per 2 seconds; the daemon needs a moment to come up)
#   WEB=1 (0 skips the web app)   WEB_ROOT=/srv/flynnos-portal   WEB_KEEP=4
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
WEB=${WEB:-1}
WEB_ROOT=${WEB_ROOT:-/srv/flynnos-portal}
WEB_KEEP=${WEB_KEEP:-4}
BINS="flynnosd flynnos-mcp flynnos-preview flynnos-previewd flynnos-copy flynnos-periscope flynnos-resolver flynnos"
# The one libpdfium build ARCADE runs: bblanchon/pdfium-binaries chromium/8193
# (linux-arm64) lib/libpdfium.so. Same pin as arcade-build.yml and
# flynnos-platform (PDFIUM_SHA256, which `flynnosd install` checks).
PDFIUM_SO_SHA256=4ced453aed02683e722630a75d1d71d8cf41da509b6bfbf4c328526132016e74
BASE="https://github.com/$REPO/releases/download/$TAG"
SIGNER_WORKFLOW="$REPO/.github/workflows/arcade-build.yml"

say() { printf '%s\n' "$*"; }
err() { printf '%s\n' "$*" >&2; }
die() { err "error: $*"; exit 1; }

[ "$(id -u)" -ne 0 ] || die "run as your normal user (flynn), not root; sudo is used where needed"
for c in curl sha256sum tar sudo systemctl; do command -v "$c" > /dev/null || die "$c is required"; done
[ "$(uname -m)" = aarch64 ] || die "this build is for aarch64, this machine is $(uname -m)"

work=$(mktemp -d)
cleanup() {
  rm -rf "$work"
  for b in $BINS; do sudo rm -f "$BIN_DIR/.$b.new" 2> /dev/null || true; done
  sudo rm -f "$LIB_DIR/.libpdfium.so.new" 2> /dev/null || true
  # a half-installed web build or link from an interrupted run
  if [ "$WEB" = 1 ]; then
    sudo rm -rf "$WEB_ROOT"/.new-* 2> /dev/null || true
    sudo rm -f "$WEB_ROOT/.current.new" "$WEB_ROOT/.previous.new" 2> /dev/null || true
  fi
}
trap cleanup EXIT
cleanup_leftovers() { for b in $BINS; do sudo rm -f "$BIN_DIR/.$b.new"; done; }
cleanup_leftovers # from an earlier interrupted run

fetch() { curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL -o "$1" "$2"; }

say "Downloading $TAG from $REPO"
fetch "$work/SHA256SUMS" "$BASE/SHA256SUMS"
tarball=$(awk 'NF==2 && $2 ~ /^flynnos-aarch64-linux-[0-9a-f]+\.tar\.gz$/ {print $2}' "$work/SHA256SUMS")
[ "$(printf '%s\n' "$tarball" | grep -c .)" -eq 1 ] || die "SHA256SUMS must name exactly one tarball"
[ "$(grep -c . "$work/SHA256SUMS")" -eq 1 ] || die "SHA256SUMS must hold exactly one line"
fetch "$work/$tarball" "$BASE/$tarball"
topdir=${tarball%.tar.gz}

say "Verifying checksum"
(cd "$work" && sha256sum -c SHA256SUMS)

if command -v gh > /dev/null && gh attestation verify --help > /dev/null 2>&1; then
  say "Verifying attestation"
  for f in "$tarball" SHA256SUMS; do
    gh attestation verify "$work/$f" --repo "$REPO" \
      --signer-workflow "$SIGNER_WORKFLOW" --source-ref refs/heads/main > /dev/null \
      || die "attestation check failed for $f (gh needs a login or GH_TOKEN)"
  done
elif [ "$REQUIRE_ATTESTATION" = 1 ]; then
  die "gh is not installed, so the attestation cannot be checked (install gh, or set REQUIRE_ATTESTATION=0 to accept the checksum alone)"
else
  err "warning: gh not found, so only the checksum was checked (it comes from the same release)."
fi

# Check the archive before unpacking it.
listing=$(tar -tzf "$work/$tarball") || die "cannot read the tarball"
while IFS= read -r p; do
  case "$p" in
    /* | .. | ../* | */.. | */../*) die "unsafe path in the tarball: $p" ;;
  esac
  case "$p" in
    "$topdir" | "$topdir"/*) ;;
    *) die "unexpected path in the tarball (not under $topdir/): $p" ;;
  esac
done <<< "$listing"
kinds=$(tar -tvzf "$work/$tarball" | cut -c1 | sort -u | tr -d '\n')
case "$kinds" in *[!-d]*) die "the tarball holds something other than files and directories" ;; esac
mkdir "$work/x"
tar -xzf "$work/$tarball" -C "$work/x" --no-same-owner
src="$work/x/$topdir"
[ -d "$src" ] && [ ! -L "$src" ] || die "unexpected tarball layout"
# a build older than the offline resolver does not ship it: leave it out of
# every list below (check, .prev copy, install, rollback) and carry on
for b in flynnos-resolver; do
  if [ ! -e "$src/$b" ]; then
    err "note: $b is not in this build; the installed one (if any) is left as it is"
    kept=""
    for k in $BINS; do [ "$k" = "$b" ] || kept="$kept $k"; done
    BINS=${kept# }
  fi
done
for b in $BINS VERSION libpdfium.so PDFIUM.sha256; do
  [ -f "$src/$b" ] && [ ! -L "$src/$b" ] || die "$b is missing or not a regular file in the tarball"
done
for b in $BINS; do chmod 0755 "$src/$b"; done
# the Portal web app: a plain tree of regular files with a build id
web_id=""
if [ "$WEB" = 1 ]; then
  [ -d "$src/web" ] && [ ! -L "$src/web" ] || die "web/ is missing from the tarball (WEB=0 skips the web app)"
  for f in index.html build.json; do
    [ -f "$src/web/$f" ] && [ ! -L "$src/web/$f" ] || die "web/$f is missing or not a regular file in the tarball"
  done
  # a build id is exactly the 12-hex commit prefix CI names the build with;
  # nothing else (`current`, `previous`, `trial`, `placeholder`...) can be one
  web_id=$(sed -n 's/.*"build_id"[[:space:]]*:[[:space:]]*"\([0-9a-f]\{12\}\)".*/\1/p' "$src/web/build.json")
  [ -n "$web_id" ] || die "web/build.json has no usable build_id (12 hex digits)"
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
[ "$(sha256sum "$src/libpdfium.so" | cut -d' ' -f1)" = "$PDFIUM_SO_SHA256" ] \
  || die "libpdfium.so in the tarball is not the pinned build"
(cd "$src" && sha256sum -c PDFIUM.sha256 > /dev/null) || die "PDFIUM.sha256 does not match libpdfium.so"

# Run the new binary before touching BIN_DIR.
# the nightly copy must parse its settings format on this machine (no key, no network)
printf '[copy]\nmode = "verify"\n' > "$work/copy-check.toml"
"$src/flynnos-copy" check-config --parse-only --config "$work/copy-check.toml" > /dev/null \
  || die "the new flynnos-copy does not run on this machine"
# the config CLI (flynnos apply) must run here too
"$src/flynnos" version > /dev/null || die "the new flynnos does not run on this machine"
new_out=$("$src/flynnosd" version) || die "the new flynnosd does not run on this machine"
new_ver=${new_out#flynnosd }
[ -n "$new_ver" ] && [ "$new_ver" != "$new_out" ] || die "unexpected output from the new flynnosd: $new_out"
read -r new_sha new_epoch < "$src/VERSION" || true
case "$new_epoch" in '' | *[!0-9]*) die "bad VERSION file in the tarball" ;; esac

old_epoch=0
old_sha=none
if [ -r "$STATE_DIR/arcade-build" ]; then read -r old_sha old_epoch < "$STATE_DIR/arcade-build" || true; fi
case "$old_epoch" in '' | *[!0-9]*) old_epoch=0 ;; esac
if [ "$FORCE" != 1 ]; then
  [ "$new_sha" != "$old_sha" ] || { say "Already up to date ($new_sha, flynnosd $new_ver). FORCE=1 reinstalls."; exit 0; }
  [ "$new_epoch" -ge "$old_epoch" ] || die "refusing a downgrade (installed build $old_sha is newer than $new_sha); FORCE=1 overrides"
fi

check_up() { # one pass: is the service healthy and running the new files?
  sudo systemctl is-active --quiet "$SERVICE" || return 1
  out=$("$BIN_DIR/flynnosd" status 2> /dev/null) || return 1
  case "$out" in
    *"health:   disabled"*) ;; # no version in this output; the process check below still runs
    *) case "$out" in *"\"version\":\"$new_ver\""*) ;; *) return 1 ;; esac ;;
  esac
  pid=$(systemctl show -p MainPID --value "$SERVICE")
  [ -n "$pid" ] && [ "$pid" != 0 ] || return 1
  [ "$(sudo sha256sum "/proc/$pid/exe" | cut -d' ' -f1)" = "$(sha256sum "$src/flynnosd" | cut -d' ' -f1)" ]
}
wait_for() { # $1 = a command that succeeds when the service is right
  i=0
  while [ "$i" -lt "$STATUS_TRIES" ]; do
    "$@" && return 0
    i=$((i + 1)); sleep 2
  done
  return 1
}
plain_ok() { sudo systemctl is-active --quiet "$SERVICE" && "$BIN_DIR/flynnosd" status > /dev/null 2>&1; }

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

# Keep .prev only from an install that works right now (flynnosd and
# flynnos-mcp together; the preview binaries too when they are there).
CORE="flynnosd flynnos-mcp"
have_current=1
for b in $CORE; do [ -f "$BIN_DIR/$b" ] || have_current=0; done
if [ "$have_current" = 1 ] && plain_ok; then
  for b in $BINS; do [ ! -f "$BIN_DIR/$b" ] || sudo cp -p "$BIN_DIR/$b" "$BIN_DIR/.$b.new"; done
  for b in $BINS; do [ ! -f "$BIN_DIR/.$b.new" ] || sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b.prev"; done
elif [ "$have_current" = 1 ]; then
  err "note: the current install is not healthy, so $BIN_DIR/*.prev is left as it was"
fi

# binaries this machine did not have before (the preview ones on a first
# update): a rollback removes them instead of restoring a .prev
fresh=""
for b in $BINS; do [ -f "$BIN_DIR/$b" ] || fresh="$fresh $b"; done
for b in $BINS; do sudo install -m 0755 "$src/$b" "$BIN_DIR/.$b.new"; done
for b in $BINS; do sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b"; done
sudo install -d -m 0755 -o root -g root "$LIB_DIR"
sudo install -m 0644 -o root -g root "$src/libpdfium.so" "$LIB_DIR/.libpdfium.so.new"
sudo mv -f "$LIB_DIR/.libpdfium.so.new" "$LIB_DIR/libpdfium.so"
# The web build goes live with the new binaries: the `current` link flips by
# renaming a new link over it, so Caddy never sees a missing or half link.
flip_web() { # $1 = the folder `current` should name
  sudo ln -sfn "$1" "$WEB_ROOT/.current.new"
  sudo mv -T "$WEB_ROOT/.current.new" "$WEB_ROOT/current"
}
if [ "$WEB" = 1 ]; then
  flip_web "$WEB_ROOT/$web_id"
  if [ -n "$old_web" ] && [ "$old_web" != "$WEB_ROOT/$web_id" ] && [ -d "$old_web" ]; then
    sudo ln -sfn "$old_web" "$WEB_ROOT/.previous.new"
    sudo mv -T "$WEB_ROOT/.previous.new" "$WEB_ROOT/previous"
  fi
fi
# PERISCOPE (its own unit, installed by hand) runs the new binary from now
if systemctl cat flynnos-periscope.service > /dev/null 2>&1; then
  sudo systemctl try-restart flynnos-periscope.service || err "note: flynnos-periscope.service did not restart"
fi
# the offline resolver (its own unit, installed by hand, off until configured)
if systemctl cat flynnos-resolver.service > /dev/null 2>&1; then
  sudo systemctl try-restart flynnos-resolver.service || err "note: flynnos-resolver.service did not restart"
fi
# the preview service (socket-activated) picks up the new worker and library
# on its next start; restart it now if it is running
if systemctl cat flynnos-preview.service > /dev/null 2>&1; then
  sudo systemctl try-restart flynnos-preview.service || err "note: flynnos-preview.service did not restart"
else
  err "note: the preview units are not installed yet; run: sudo $BIN_DIR/flynnosd install"
fi

say "Restarting $SERVICE"
web_ok() { [ "$WEB" != 1 ] || [ -f "$WEB_ROOT/current/index.html" ]; }
if sudo systemctl restart "$SERVICE" && wait_for check_up && web_ok; then
  say "OK: $SERVICE is up and running the new binary"
else
  err "the update did not come up cleanly"
  rollback_ok=0
  # the web app goes back with the daemon, so the two never drift apart
  if [ "$WEB" = 1 ] && [ -n "$old_web" ] && [ -d "$old_web" ]; then
    err "Putting the previous web build back"
    flip_web "$old_web"
  fi
  if [ -f "$BIN_DIR/flynnosd.prev" ] && [ -f "$BIN_DIR/flynnos-mcp.prev" ]; then
    err "Rolling back to the previous binaries"
    for b in $BINS; do
      case " $fresh " in *" $b "*) continue ;; esac
      [ ! -f "$BIN_DIR/$b.prev" ] || sudo cp -p "$BIN_DIR/$b.prev" "$BIN_DIR/.$b.new"
    done
    for b in $BINS; do [ ! -f "$BIN_DIR/.$b.new" ] || sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b"; done
    for b in $fresh; do sudo rm -f "$BIN_DIR/$b"; done
    if sudo systemctl restart "$SERVICE" && wait_for plain_ok; then rollback_ok=1; fi
    if systemctl cat flynnos-periscope.service > /dev/null 2>&1; then
      sudo systemctl try-restart flynnos-periscope.service || err "note: flynnos-periscope.service did not restart"
    fi
    if systemctl cat flynnos-resolver.service > /dev/null 2>&1; then
      sudo systemctl try-restart flynnos-resolver.service || err "note: flynnos-resolver.service did not restart"
    fi
    # the preview service runs the restored worker from its next start
    if systemctl cat flynnos-preview.service > /dev/null 2>&1; then
      sudo systemctl try-restart flynnos-preview.service || err "note: flynnos-preview.service did not restart"
    fi
    if [ "$rollback_ok" = 1 ]; then err "Rolled back; the previous version is running"
    else err "Rollback also failed; check: sudo journalctl --namespace=flynnos -u $SERVICE"; fi
  else
    err "No previous binaries to roll back to; check: sudo journalctl --namespace=flynnos -u $SERVICE"
  fi
  exit 1
fi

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

sudo mkdir -p "$STATE_DIR"
printf '%s %s\n' "$new_sha" "$new_epoch" | sudo tee "$STATE_DIR/arcade-build" > /dev/null
[ "$WEB" != 1 ] || say "Portal web build now served: $web_id (previous kept for rollback)"
say "Running now: $("$BIN_DIR/flynnosd" version) (build $new_sha). flynnos-mcp sessions already open keep the old binary until restarted."
say "Previews: after a first install of the preview units (sudo $BIN_DIR/flynnosd install), check them with scripts/arcade-preview-smoke.sh --unit"
