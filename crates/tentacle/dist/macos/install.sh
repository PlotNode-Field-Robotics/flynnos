#!/bin/bash
# Install the Tentacle on a Mac from a GitHub release (FT-821 M6).
#
#   sudo bash install.sh [--config FILE] [--kora-pub FILE] [--version V]
#   sudo bash install.sh ... --tarball /ABS/FILE --sums /ABS/SHA256SUMS \
#     --attested-elsewhere
#
# One admin prompt per Mac (Flynn's answer to Q10): this one sudo run does
# everything, and no standing sudo rule is ever added. Run it from a copy
# of the dist/macos/ folder (it installs the two launchd plists and the
# example config from next to itself).
#
# 1. Downloads the pinned release tarball and SHA256SUMS into a temp folder
#    and checks both with `gh attestation verify --signer-workflow
#    --source-ref` (built by this repo's release workflow from the tag
#    tentacle-v<version>), then the tarball against its one line in
#    SHA256SUMS. gh runs as the user who ran sudo (SUDO_USER), never as
#    root: that user's gh must be signed in. Without gh, or with no signed-in
#    user, run ../verify-release.sh --target aarch64-apple-darwin on a
#    trusted machine and pass --tarball --sums --attested-elsewhere. Nothing is unpacked before both pass. `tentacle --version`
#    must equal the pinned version and check-config must pass on the new
#    config and on an existing /etc/tentacle/tentacle.toml.
#    --tarball/--sums skip the download and the attestation step (run
#    ../verify-release.sh --target aarch64-apple-darwin on a trusted machine
#    first), so they are refused without --attested-elsewhere.
# 2. Makes the hidden service user and group _tentacle if missing (a free
#    id under 500, no shell, no home, no password).
# 3. Installs the binary to /usr/local/libexec/flynnos/ (every folder on
#    the way root-owned and not writable by group or others, checked), the
#    config to /etc/tentacle/ (an existing one is always kept) and Kora's
#    public key (--kora-pub FILE) if there is none; makes /var/db/tentacle
#    (_tentacle 0700: key, spool, cursors), /var/log/tentacle (_tentacle
#    0750) and /var/db/tentacle-oslog (root:_tentacle 0750: the only folder
#    root's log job writes to, so _tentacle can read but never redirect it),
#    and the newsyslog entry that rotates that file as root.
# 4. Makes the device key and writes and (re)loads the two LaunchDaemons:
#    org.flynnos.tentacle-oslog (root, only Apple's /usr/bin/log) and
#    org.flynnos.tentacle (_tentacle). An upgrade restarts the Tentacle; the
#    log job is reloaded only if its plist changed.
# 5. Prints the device key's fingerprint, to accept in Kora.
#
# No FlynnOS code runs as root after the install. No Full Disk Access is
# asked for. Needs: bash, shasum, tar, launchctl, dscl, and (without
# --tarball) curl and gh signed in.
set -euo pipefail
# Folders made on the way (/usr/local/libexec) must be readable by _tentacle,
# whatever umask the caller (sudo, an ssh tool) runs with.
umask 022

# Pinned: equal to crates/tentacle/Cargo.toml's version (a test checks it).
VERSION=0.3.37
REPO=PlotNode-Field-Robotics/flynnos
WORKFLOW=.github/workflows/tentacle-release.yml
TARGET=aarch64-apple-darwin

LIBEXEC=/usr/local/libexec/flynnos
ETC=/etc/tentacle
STATE=/var/db/tentacle
LOGS=/var/log/tentacle
OSLOG_DIR=/var/db/tentacle-oslog
NEWSYSLOG=/etc/newsyslog.d/org.flynnos.tentacle-oslog.conf
ERR=/var/log/org.flynnos.tentacle.err
DAEMONS=/Library/LaunchDaemons
USER_NAME=_tentacle
JOB=org.flynnos.tentacle
OSLOG_JOB=org.flynnos.tentacle-oslog

usage() {
  echo "usage: sudo bash install.sh [--config FILE] [--kora-pub FILE] [--version V]" >&2
  echo "         [--tarball /ABS/FILE --sums /ABS/SHA256SUMS --attested-elsewhere]" >&2
  exit 2
}

die() {
  echo "install.sh: $*" >&2
  exit 1
}

config_src=""
kora_pub_src=""
tarball=""
sums=""
attested_elsewhere=0
while [ $# -gt 0 ]; do
  case "$1" in
    --config)
      [ $# -ge 2 ] || usage
      config_src=$2
      shift
      ;;
    --kora-pub)
      [ $# -ge 2 ] || usage
      kora_pub_src=$2
      shift
      ;;
    --version)
      [ $# -ge 2 ] || usage
      VERSION=$2
      shift
      ;;
    --tarball)
      [ $# -ge 2 ] || usage
      tarball=$2
      shift
      ;;
    --sums)
      [ $# -ge 2 ] || usage
      sums=$2
      shift
      ;;
    --attested-elsewhere) attested_elsewhere=1 ;;
    -h | --help) usage ;;
    *) usage ;;
  esac
  shift
done

# Local files: both, absolute, and only with --attested-elsewhere.
local_files=0
if [ -n "$tarball" ] || [ -n "$sums" ]; then
  local_files=1
  [ -n "$tarball" ] && [ -n "$sums" ] || die "--tarball and --sums go together"
  [ "$attested_elsewhere" -eq 1 ] \
    || die "--tarball skips the attestation check: refused without --attested-elsewhere (run verify-release.sh on a machine with gh first)"
  [[ "$tarball" == /* ]] || die "--tarball must be an absolute path"
  [[ "$sums" == /* ]] || die "--sums must be an absolute path"
  [ -f "$tarball" ] || die "missing $tarball"
  [ -f "$sums" ] || die "missing $sums"
elif [ "$attested_elsewhere" -eq 1 ]; then
  die "--attested-elsewhere only goes with --tarball and --sums"
fi

[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3"
[ "$(id -u)" -eq 0 ] || die "run as root (sudo bash install.sh ...)"
[ "$(uname -s)" = Darwin ] || die "this is the macOS installer (Linux: ../install.sh)"
[ "$(uname -m)" = arm64 ] || die "no release for $(uname -m) (Apple Silicon only)"
f="tentacle-$VERSION-$TARGET.tar.gz"
if [ "$local_files" -eq 1 ] && [ "$(basename "$tarball")" != "$f" ]; then
  die "--tarball must be $f, not $(basename "$tarball")"
fi

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
for x in "$here/$JOB.plist" "$here/$OSLOG_JOB.plist" "$here/$OSLOG_JOB.newsyslog.conf"; do
  [ -f "$x" ] || die "missing $x (run from a copy of the dist/macos/ folder)"
done
config_src=${config_src:-$here/tentacle.macos.toml}
[ -f "$config_src" ] || die "missing config $config_src"
[ -z "$kora_pub_src" ] || [ -f "$kora_pub_src" ] || die "missing $kora_pub_src"

for c in shasum tar launchctl dscl plutil stat; do
  command -v "$c" > /dev/null || die "needs $c"
done
# gh runs as the user who ran sudo, never as root (root has no gh login,
# and Homebrew's gh is that user's file). sudo's PATH may not hold it.
as_user() {
  if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    sudo -u "$SUDO_USER" -H "$@"
  else
    "$@"
  fi
}
gh_bin=""
if [ "$local_files" -eq 0 ]; then
  command -v curl > /dev/null || die "needs curl"
  for g in "$(command -v gh || true)" /opt/homebrew/bin/gh /usr/local/bin/gh; do
    if [ -n "$g" ] && [ -x "$g" ]; then
      gh_bin=$g
      break
    fi
  done
  [ -n "$gh_bin" ] \
    || die "needs gh signed in as ${SUDO_USER:-you}; or use verify-release.sh and --attested-elsewhere"
fi

# A folder root installs into must be root's all the way up: no other user
# may rename or replace any part of the path.
root_path() {
  local d=$1 m
  while :; do
    m=$(stat -f '%u %Lp' "$d") || die "cannot stat $d"
    [ "${m%% *}" = 0 ] || die "$d is not owned by root"
    [ $((8#${m##* } & 8#022)) -eq 0 ] || die "$d is writable by group or others"
    [ "$d" = / ] && break
    d=$(dirname "$d")
  done
}

# Root's own temp folder in sticky /private/tmp (never a TMPDIR another
# user owns, who could swap it between the checks and the install).
work=$(mktemp -d /private/tmp/tentacle-install.XXXXXX)
trap 'rm -rf "$work"' EXIT
# Readable (not writable) by the user gh runs as: only the public release
# files go here.
chmod 0755 "$work"
trap 'exit 130' INT TERM HUP

# ---- 1. Get, verify, unpack. ----
if [ "$local_files" -eq 0 ]; then
  base="https://github.com/$REPO/releases/download/tentacle-v$VERSION"
  echo "Downloading $f"
  curl -fsSL -o "$work/$f" "$base/$f"
  curl -fsSL -o "$work/SHA256SUMS" "$base/SHA256SUMS"
  chmod 0644 "$work/$f" "$work/SHA256SUMS"
  for x in "$f" SHA256SUMS; do
    as_user "$gh_bin" attestation verify "$work/$x" -R "$REPO" \
      --signer-workflow "$REPO/$WORKFLOW" \
      --source-ref "refs/tags/tentacle-v$VERSION"
  done
else
  cp -- "$tarball" "$work/$f"
  cp -- "$sums" "$work/SHA256SUMS"
  {
    echo "WARNING: --attested-elsewhere: this script did NOT check the attestation."
    echo "WARNING: you must already have run, on a trusted machine, for both $f and SHA256SUMS:"
    echo "WARNING:   gh attestation verify FILE -R $REPO --signer-workflow $REPO/$WORKFLOW --source-ref refs/tags/tentacle-v$VERSION"
    echo "WARNING: Only the checksum is checked here."
  } >&2
fi
f_re=${f//./\\.}
grep -E "^[0-9a-f]{64}  $f_re\$" "$work/SHA256SUMS" > "$work/one.sum" || true
[ "$(wc -l < "$work/one.sum" | tr -d ' ')" -eq 1 ] \
  || die "SHA256SUMS must hold exactly one line for $f"
(cd "$work" && shasum -a 256 -c --strict one.sum)

tar -C "$work" -xzf "$work/$f"
bin=$work/tentacle-$VERSION-$TARGET/tentacle
[ -x "$bin" ] || die "the tarball has no tentacle binary"
got=$("$bin" --version)
[ "$got" = "tentacle $VERSION" ] || die "tentacle --version says '$got', not 'tentacle $VERSION'"
echo "tentacle $VERSION"
"$bin" check-config --config "$config_src"
if [ -e "$ETC/tentacle.toml" ]; then
  "$bin" check-config --config "$ETC/tentacle.toml"
fi

# ---- 2. The hidden service user. ----
# The lowest id from 400 to 499 that is free both as a user id and as a
# group id (ids under 500 are hidden from the login window).
free_id() {
  local used id
  used=$( (dscl . -list /Users UniqueID; dscl . -list /Groups PrimaryGroupID) | awk '{print $2}')
  for id in $(seq 400 499); do
    if ! grep -qx "$id" <<< "$used"; then
      echo "$id"
      return 0
    fi
  done
  return 1
}
if ! dscl . -read "/Users/$USER_NAME" > /dev/null 2>&1; then
  id=$(free_id) || die "no free id from 400 to 499 for $USER_NAME"
  if ! dscl . -read "/Groups/$USER_NAME" > /dev/null 2>&1; then
    dscl . -create "/Groups/$USER_NAME"
    dscl . -create "/Groups/$USER_NAME" PrimaryGroupID "$id"
    dscl . -create "/Groups/$USER_NAME" Password '*'
    dscl . -create "/Groups/$USER_NAME" RealName "Tentacle"
  fi
  gid=$(dscl . -read "/Groups/$USER_NAME" PrimaryGroupID | awk '{print $2}')
  dscl . -create "/Users/$USER_NAME"
  dscl . -create "/Users/$USER_NAME" UniqueID "$id"
  dscl . -create "/Users/$USER_NAME" PrimaryGroupID "$gid"
  dscl . -create "/Users/$USER_NAME" UserShell /usr/bin/false
  dscl . -create "/Users/$USER_NAME" NFSHomeDirectory /var/empty
  dscl . -create "/Users/$USER_NAME" Password '*'
  dscl . -create "/Users/$USER_NAME" RealName "Tentacle"
  dscl . -create "/Users/$USER_NAME" IsHidden 1
  echo "Made the hidden user $USER_NAME ($id)"
fi
id "$USER_NAME" > /dev/null 2>&1 || die "could not make the user $USER_NAME"

# ---- 3. Files. ----
install -d -o root -g wheel -m 0755 "$LIBEXEC"
root_path "$LIBEXEC"
install -o root -g wheel -m 0755 "$bin" "$LIBEXEC/tentacle.new"
mv -f "$LIBEXEC/tentacle.new" "$LIBEXEC/tentacle"
install -d -o root -g wheel -m 0755 "$ETC"
root_path "$ETC"
if [ -e "$ETC/tentacle.toml" ]; then
  echo "Kept the existing $ETC/tentacle.toml"
else
  install -o root -g "$USER_NAME" -m 0640 "$config_src" "$ETC/tentacle.toml"
  echo "Installed $ETC/tentacle.toml from $(basename "$config_src")"
fi
if [ -n "$kora_pub_src" ]; then
  if [ -e "$ETC/kora.pub" ]; then
    echo "Kept the existing $ETC/kora.pub"
  else
    install -o root -g wheel -m 0644 "$kora_pub_src" "$ETC/kora.pub"
  fi
fi
install -d -o "$USER_NAME" -g "$USER_NAME" -m 0700 "$STATE"
install -d -o "$USER_NAME" -g "$USER_NAME" -m 0750 "$LOGS"
# Root's log job writes only here: root-owned, so _tentacle (group, read
# only) can never swap the file for a link. New files take this group.
install -d -o root -g "$USER_NAME" -m 0750 "$OSLOG_DIR"
root_path "$OSLOG_DIR"
root_path /etc/newsyslog.d
install -o root -g wheel -m 0644 "$here/$OSLOG_JOB.newsyslog.conf" "$NEWSYSLOG"
# The Tentacle's stderr: a file in root-owned /var/log that launchd opens
# for it (owned by _tentacle so it can write; it cannot rename or replace
# it). It has no size limit (a limit would stop the Tentacle): keep one old
# copy past 1 MiB, at each install.
if [ -f "$ERR" ] && [ ! -L "$ERR" ] && [ "$(stat -f %z "$ERR")" -gt 1048576 ]; then
  mv -f "$ERR" "$ERR.0"
fi
if [ ! -f "$ERR" ] || [ -L "$ERR" ]; then
  rm -f "$ERR"
  : > "$ERR"
  chown "$USER_NAME:$USER_NAME" "$ERR"
  chmod 0640 "$ERR"
fi
# The config the job will run with must pass before anything is loaded.
"$LIBEXEC/tentacle" check-config --config "$ETC/tentacle.toml"

# ---- 4. The launchd jobs. ----
# Load (or reload) one LaunchDaemon. With "if-changed", a job whose plist
# is unchanged and that is loaded is left running.
load_job() {
  local label=$1 mode=$2 dst=$DAEMONS/$1.plist
  local changed=1
  if [ -f "$dst" ] && cmp -s "$here/$label.plist" "$dst"; then
    changed=0
  fi
  plutil -lint "$here/$label.plist" > /dev/null || die "$label.plist is not a valid plist"
  install -o root -g wheel -m 0644 "$here/$label.plist" "$dst"
  if launchctl print "system/$label" > /dev/null 2>&1; then
    if [ "$mode" = if-changed ] && [ "$changed" -eq 0 ]; then
      echo "$label: unchanged, left running"
      return 0
    fi
    launchctl bootout "system/$label" 2> /dev/null || true
    # bootout returns before the job is gone
    for _ in $(seq 1 50); do
      launchctl print "system/$label" > /dev/null 2>&1 || break
      sleep 0.2
    done
  fi
  launchctl enable "system/$label"
  launchctl bootstrap system "$dst"
  echo "$label: loaded"
}
load_job "$OSLOG_JOB" if-changed
# ---- 5. The key to accept. ----
# Made now (on first use, as _tentacle, in $STATE), before the Tentacle
# starts, so only one process ever makes it.
pub=$(sudo -u "$USER_NAME" "$LIBEXEC/tentacle" pubkey --config "$ETC/tentacle.toml")
# FT-1367: planned work, for the Tentacle to read: who, what, which job and
# an end that always comes (ten minutes). Root writes it into /var/run, which
# only root can write; the Tentacle believes nothing else. Best effort.
_now=$(date +%s)
printf 'tentacle-planned/1\nwho=install\nwhat=macos\nunits=%s\nstart=%s\nend=%s\n' "tentacle.service" "$_now" "$((_now + 600))" > /var/run/tentacle-planned.new 2> /dev/null \
  && chmod 0644 /var/run/tentacle-planned.new && mv -f /var/run/tentacle-planned.new /var/run/tentacle-planned || true
load_job "$JOB" always

echo
echo "Installed tentacle $VERSION. Accept this key in Kora (it waits until you do):"
echo "$pub"
echo
echo "Check: launchctl print system/$JOB | grep state"
echo "Its errors, if any: $ERR"
