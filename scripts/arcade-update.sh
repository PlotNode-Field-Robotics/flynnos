#!/usr/bin/env bash
# Update flynnosd and flynnos-mcp on ARCADE from the rolling `arcade-latest` release.
#
# Run as the normal user (flynn); it uses sudo only to install and restart.
# Needs: curl, sha256sum, tar, sudo, systemd. `gh` is optional (see below).
#
# What it does:
#   1. downloads SHA256SUMS and the tarball it names from the arcade-latest release
#   2. verifies the checksum
#   3. verifies the build provenance attestation if `gh attestation verify` exists
#   4. keeps the current binaries as <name>.prev, installs the new ones atomically
#      (copy to a temp name in the same directory, then mv)
#   5. restarts flynnosd and checks `flynnosd status`; if that fails, puts the
#      .prev binaries back, restarts again, and exits 1
#   6. prints the version now running
#
# Trust: without `gh`, the checksum file comes from the same release as the tarball,
# so it catches a bad download but NOT a tampered release. The attestation is the
# real check (it ties the files to this repo's workflow run). Install `gh` on
# ARCADE and the check turns on by itself; set REQUIRE_ATTESTATION=1 to refuse to
# install without it.
#
# Environment (all optional):
#   REPO=PlotNode-Field-Robotics/flynnos   TAG=arcade-latest
#   BIN_DIR=/usr/local/bin   SERVICE=flynnosd   REQUIRE_ATTESTATION=0
#   STATUS_TRIES=10   (one try per 2 seconds; the daemon needs a moment to come up)
set -euo pipefail

REPO=${REPO:-PlotNode-Field-Robotics/flynnos}
TAG=${TAG:-arcade-latest}
BIN_DIR=${BIN_DIR:-/usr/local/bin}
SERVICE=${SERVICE:-flynnosd}
REQUIRE_ATTESTATION=${REQUIRE_ATTESTATION:-0}
STATUS_TRIES=${STATUS_TRIES:-10}
BINS="flynnosd flynnos-mcp"
BASE="https://github.com/$REPO/releases/download/$TAG"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -ne 0 ] || die "run as your normal user (flynn), not root; sudo is used where needed"
for c in curl sha256sum tar sudo; do command -v "$c" > /dev/null || die "$c is required"; done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

say "Downloading $TAG from $REPO"
curl --proto '=https' --tlsv1.2 -fsSL -o "$work/SHA256SUMS" "$BASE/SHA256SUMS"
tarball=$(awk 'NF==2 && $2 ~ /^flynnos-aarch64-linux-[0-9a-f]+\.tar\.gz$/ {print $2}' "$work/SHA256SUMS")
[ "$(printf '%s\n' "$tarball" | grep -c .)" -eq 1 ] || die "SHA256SUMS must name exactly one tarball"
curl --proto '=https' --tlsv1.2 -fsSL -o "$work/$tarball" "$BASE/$tarball"

say "Verifying checksum"
(cd "$work" && sha256sum -c SHA256SUMS)

if command -v gh > /dev/null && gh attestation verify --help > /dev/null 2>&1; then
  say "Verifying attestation"
  gh attestation verify "$work/$tarball" --repo "$REPO" > /dev/null \
    || die "attestation check failed for $tarball"
  gh attestation verify "$work/SHA256SUMS" --repo "$REPO" > /dev/null \
    || die "attestation check failed for SHA256SUMS"
elif [ "$REQUIRE_ATTESTATION" = 1 ]; then
  die "gh is not installed and REQUIRE_ATTESTATION=1"
else
  say "warning: gh not found, so only the checksum was checked (it comes from the same release)."
  say "         Install gh on ARCADE to verify the build attestation."
fi

# Unpack into a fresh directory; only the two expected files are used.
mkdir "$work/x"
tar -xzf "$work/$tarball" -C "$work/x"
src=$(find "$work/x" -mindepth 1 -maxdepth 1 -type d | head -1)
[ -n "$src" ] || die "unexpected tarball layout"
for b in $BINS; do [ -x "$src/$b" ] || die "$b missing from the tarball"; done
new_version=$("$src/flynnosd" version 2>&1 | head -1 || true)

# Put the new files next to their final names, so the final mv is atomic.
for b in $BINS; do
  sudo install -m 0755 "$src/$b" "$BIN_DIR/.$b.new"
done

had_prev=0
for b in $BINS; do
  if [ -e "$BIN_DIR/$b" ]; then
    sudo cp -p "$BIN_DIR/$b" "$BIN_DIR/$b.prev"
    had_prev=1
  fi
done
for b in $BINS; do sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b"; done

status_ok() {
  i=0
  while [ "$i" -lt "$STATUS_TRIES" ]; do
    if "$BIN_DIR/flynnosd" status > /dev/null 2>&1; then return 0; fi
    i=$((i + 1)); sleep 2
  done
  return 1
}

say "Restarting $SERVICE"
sudo systemctl restart "$SERVICE" || true
if status_ok; then
  say "OK: $SERVICE is up"
else
  say "flynnosd status failed after the update" >&2
  if [ "$had_prev" = 1 ]; then
    say "Rolling back to the previous binaries" >&2
    for b in $BINS; do
      [ -e "$BIN_DIR/$b.prev" ] && sudo cp -p "$BIN_DIR/$b.prev" "$BIN_DIR/.$b.new" && sudo mv -f "$BIN_DIR/.$b.new" "$BIN_DIR/$b"
    done
    sudo systemctl restart "$SERVICE" || true
    if status_ok; then say "Rolled back; previous version is running" >&2
    else say "Rollback also failed; check: sudo journalctl -u $SERVICE" >&2; fi
  else
    say "No previous binaries to roll back to" >&2
  fi
  exit 1
fi

say "Running now: $("$BIN_DIR/flynnosd" version 2>&1 | head -1) (tarball $tarball, built from $new_version)"
