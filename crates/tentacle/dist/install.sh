#!/usr/bin/env bash
# Install the Tentacle from a GitHub release (FT-826).
#
#   sudo bash install.sh [--pikvm] [--config FILE] [--kora-pub FILE] [--version V]
#   sudo bash install.sh [--pikvm] ... --tarball /ABS/FILE --sums /ABS/SHA256SUMS \
#     --attested-elsewhere
#
# Run it from a copy of this dist/ folder (it installs the unit, the drop-in
# and the example config from next to itself) on the device, as root.
#
# 1. Downloads the pinned release tarball and SHA256SUMS into a temp folder.
# 2. Checks both with `gh attestation verify --signer-workflow --source-ref`
#    (they were built by this repo's release workflow from the tag
#    tentacle-v<version>) and the tarball against its one line in SHA256SUMS.
#    Nothing is unpacked before both pass. After unpacking, `tentacle
#    --version` and `tentacle-act --version` must equal the pinned version,
#    and the new binary's check-config must pass on the new config and on an
#    existing /etc/tentacle/tentacle.toml.
# 3. Installs the binary to /usr/local/bin, the unit, and the config
#    (--config FILE, else the example; an existing config is always kept),
#    and Kora's public key (--kora-pub FILE) if /etc/tentacle has none.
# 4. Makes the tentacle user if it is missing.
# 5. Enables the unit. It does not start it; an upgrade restarts it only if
#    it was already running.
#
# A device with no signed-in gh (the PiKVM): run verify-release.sh on a
# trusted machine that has gh, copy the two verified files to the device and
# pass them with --tarball and --sums (absolute paths). That skips the
# download and the attestation step, so it is refused unless
# --attested-elsewhere is given too. The checksum check, the version checks,
# check-config, rw/ro and keygen all still run here.
#
# --pikvm: the PiKVM's root is read-only. The install runs inside `rw` ...
# `ro` (a trap runs `ro` on every exit, error or not), adds the PiKVM drop-in
# (state and spool on tmpfs under /run/tentacle) and the sysusers.d file, and
# writes the device key once with `tentacle keygen --out
# /etc/tentacle/device.key` if there is none (owner tentacle, mode 0600).
#
# Every file is replaced in one step (a copy beside it, synced, then `mv`),
# the programs last, so a power cut leaves a whole old or new file, and the
# Tentacle's version moves only when the rest is in place. The files it
# replaces are kept as FILE.prev.
#
# It never installs or enables tentacle-act or the Docker proxy (units already
# installed are updated with the rest), and never touches kvmd.
# Needs: bash, sha256sum, tar, systemctl, and (without --tarball) curl and gh
# signed in.
set -euo pipefail

# Pinned: equal to crates/tentacle/Cargo.toml's version (a test checks it).
VERSION=0.3.66
REPO=PlotNode-Field-Robotics/flynnos
WORKFLOW=.github/workflows/tentacle-release.yml

PREFIX=/usr/local/bin
ETC=/etc/tentacle
UNIT_DIR=/etc/systemd/system
KEY=$ETC/device.key
ACT=/usr/libexec/tentacle-act
# Holds the version being installed, from the first unit replaced until the
# programs are: the .prev units of an install that did not finish are kept.
UNFINISHED=$ETC/install-unfinished

usage() {
  echo "usage: sudo bash install.sh [--pikvm] [--config FILE] [--kora-pub FILE] [--version V]" >&2
  echo "         [--tarball /ABS/FILE --sums /ABS/SHA256SUMS --attested-elsewhere]" >&2
  exit 2
}

die() {
  echo "install.sh: $*" >&2
  exit 1
}

pikvm=0
config_src=""
kora_pub_src=""
tarball=""
sums=""
attested_elsewhere=0
while [ $# -gt 0 ]; do
  case "$1" in
    --pikvm) pikvm=1 ;;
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
[ "$(uname -s)" = Linux ] || die "the Tentacle runs on Linux only"
case "$(uname -m)" in
  x86_64) target=x86_64-unknown-linux-musl ;;
  aarch64 | arm64) target=aarch64-unknown-linux-musl ;;
  *) die "no release for $(uname -m)" ;;
esac
f="tentacle-$VERSION-$target.tar.gz"
if [ "$local_files" -eq 1 ] && [ "$(basename "$tarball")" != "$f" ]; then
  die "--tarball must be $f (version $VERSION, this machine's target), not $(basename "$tarball")"
fi

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
unit_src=$here/tentacle.service
if [ "$pikvm" -eq 1 ]; then
  default_config=$here/pikvm/tentacle.pikvm.toml
  dropin_src=$here/pikvm/tentacle.service.d/pikvm.conf
  sysusers_src=$here/pikvm/sysusers.d/tentacle.conf
  for x in "$dropin_src" "$sysusers_src"; do
    [ -f "$x" ] || die "missing $x (run from a copy of the dist/ folder)"
  done
  for c in rw ro systemd-sysusers; do
    command -v "$c" > /dev/null || die "--pikvm needs the PiKVM's $c command"
  done
else
  default_config=$here/tentacle.example.toml
fi
[ -f "$unit_src" ] || die "missing $unit_src (run from a copy of the dist/ folder)"
config_src=${config_src:-$default_config}
[ -f "$config_src" ] || die "missing config $config_src"
[ -z "$kora_pub_src" ] || [ -f "$kora_pub_src" ] || die "missing $kora_pub_src"

needs="sha256sum tar systemctl"
# The default path downloads and requires the attestation check: curl and gh.
[ "$local_files" -eq 1 ] || needs="$needs curl gh"
for c in $needs; do
  command -v "$c" > /dev/null || die "needs $c"
done

# put MODE SRC DEST [install options]: replace DEST in one step.
put() {
  pending_new+=("$3.new")
  install -m "$1" "${@:4}" "$2" "$3.new"
  sync "$3.new"
  mv -f "$3.new" "$3"
  sync "$(dirname "$3")"
  # SELinux: the label the path should have, where there is such a thing.
  if command -v restorecon > /dev/null 2>&1; then
    restorecon "$3" || true
  fi
}

# keep MODE FILE: FILE.prev becomes FILE, or goes when there is no FILE.
keep() {
  if [ -f "$2" ]; then
    put "$1" "$2" "$2.prev"
  else
    rm -f "$2.prev"
  fi
}

work=$(mktemp -d)
# The .new files this run has not moved into place yet.
pending_new=()
cleanup() {
  rm -rf "$work"
  [ "${#pending_new[@]}" -eq 0 ] || rm -f "${pending_new[@]}" 2>/dev/null || true
}
trap cleanup EXIT
# A signal exits through the EXIT trap too (on a PiKVM that runs ro).
trap 'exit 130' INT TERM HUP

# ---- 1. Get the files into the temp folder. ----
if [ "$local_files" -eq 0 ]; then
  base="https://github.com/$REPO/releases/download/tentacle-v$VERSION"
  echo "Downloading $f"
  curl -fsSL -o "$work/$f" "$base/$f"
  curl -fsSL -o "$work/SHA256SUMS" "$base/SHA256SUMS"
else
  cp -- "$tarball" "$work/$f"
  cp -- "$sums" "$work/SHA256SUMS"
fi

# ---- 2. Verify: provenance, then the one checksum line. ----
if [ "$local_files" -eq 0 ]; then
  for x in "$f" SHA256SUMS; do
    gh attestation verify "$work/$x" -R "$REPO" \
      --signer-workflow "$REPO/$WORKFLOW" \
      --source-ref "refs/tags/tentacle-v$VERSION"
  done
else
  {
    echo "WARNING: --attested-elsewhere: this script did NOT check the attestation."
    echo "WARNING: you must already have run, on a trusted machine, for both $f and SHA256SUMS:"
    echo "WARNING:   gh attestation verify FILE -R $REPO --signer-workflow $REPO/$WORKFLOW --source-ref refs/tags/tentacle-v$VERSION"
    echo "WARNING: (verify-release.sh does that). Only the checksum is checked here."
  } >&2
fi
f_re=${f//./\\.}
grep -E "^[0-9a-f]{64}  $f_re\$" "$work/SHA256SUMS" > "$work/one.sum" || true
[ "$(wc -l < "$work/one.sum")" -eq 1 ] \
  || die "SHA256SUMS must hold exactly one line for $f"
(cd "$work" && sha256sum -c --strict one.sum)

# Only now unpack.
tar -C "$work" -xzf "$work/$f"
bin=$work/tentacle-$VERSION-$target/tentacle
act_bin=$work/tentacle-$VERSION-$target/tentacle-act
[ -x "$bin" ] || die "the tarball has no tentacle binary"
[ -x "$act_bin" ] || die "the tarball has no tentacle-act binary"
got=$("$bin" --version)
[ "$got" = "tentacle $VERSION" ] || die "tentacle --version says '$got', not 'tentacle $VERSION'"
got=$("$act_bin" --version)
[ "$got" = "tentacle-act $VERSION" ] \
  || die "tentacle-act --version says '$got', not 'tentacle-act $VERSION'"
echo "tentacle $VERSION"
# The new binary must accept the config, and on an upgrade the kept one,
# before anything is installed.
"$bin" check-config --config "$config_src"
if [ -e "$ETC/tentacle.toml" ]; then
  "$bin" check-config --config "$ETC/tentacle.toml"
fi

# ---- 3. Install (inside rw ... ro on a PiKVM). ----
if [ "$pikvm" -eq 1 ]; then
  ro_at_exit() {
    local rc=$?
    # first: the .new files are on the root that ro closes
    cleanup || true
    # ro's own trace must not be the last line the updater reads
    ro >/dev/null 2>&1 || echo "install.sh: ro failed; run ro by hand" >&2
    exit "$rc"
  }
  trap ro_at_exit EXIT
  rw
fi

# What is about to be replaced is kept, when it is another version.
if [ -x "$PREFIX/tentacle" ]; then
  have=$("$PREFIX/tentacle" --version 2>/dev/null | head -n 1) || have=""
  if [ "$have" != "tentacle $VERSION" ]; then
    keep 0755 "$PREFIX/tentacle"
    # act and the units go in before the program: after an install that did
    # not finish they are not the running version's
    if [ ! -f "$UNFINISHED" ] || [ "$have" = "tentacle $(cat "$UNFINISHED")" ]; then
      keep 0755 "$ACT"
      for x in tentacle.service tentacle.service.d/pikvm.conf tentacle-act@.service tentacle-act.socket \
        docker-events-proxy.socket docker-events-proxy.service; do
        keep 0644 "$UNIT_DIR/$x"
      done
    fi
  fi
fi

# Before the user is made: systemd-sysusers reads it.
if [ "$pikvm" -eq 1 ]; then
  install -d -m 0755 /etc/sysusers.d
  put 0644 "$sysusers_src" /etc/sysusers.d/tentacle.conf
fi

# FT-1377: a hand-made SMART drop-in left 0600 makes systemd warn "marked
# world-inaccessible" at every reload. It holds only groups and capabilities
# (tentacle-smart.conf), no secret: systemd's usual mode.
smart_dropin=$UNIT_DIR/tentacle.service.d/smart.conf
if [ -f "$smart_dropin" ] && [ ! -L "$smart_dropin" ]; then
  chmod 0644 "$smart_dropin"
fi

# ---- 4. The tentacle user. ----
if ! id tentacle > /dev/null 2>&1; then
  if [ "$pikvm" -eq 1 ]; then
    systemd-sysusers /etc/sysusers.d/tentacle.conf
  else
    nologin=$(command -v nologin || echo /usr/sbin/nologin)
    useradd --system --no-create-home --shell "$nologin" tentacle
  fi
fi
id tentacle > /dev/null 2>&1 || die "could not make the tentacle user"

install -d -m 0755 "$ETC"
if [ -e "$ETC/tentacle.toml" ]; then
  echo "Kept the existing $ETC/tentacle.toml"
else
  put 0640 "$config_src" "$ETC/tentacle.toml" -o root -g tentacle
  echo "Installed $ETC/tentacle.toml from $(basename "$config_src")"
fi
if [ -n "$kora_pub_src" ]; then
  if [ -e "$ETC/kora.pub" ]; then
    echo "Kept the existing $ETC/kora.pub"
  else
    put 0644 "$kora_pub_src" "$ETC/kora.pub"
  fi
fi

# ---- The device key (PiKVM: written once, here, never by the service). ----
if [ "$pikvm" -eq 1 ]; then
  if [ -e "$KEY" ]; then
    echo "Kept the existing device key $KEY"
  else
    "$bin" keygen --out "$KEY"
  fi
  chown tentacle:tentacle "$KEY"
  chmod 0600 "$KEY"
fi

# ---- The units, then the programs. ----
# The config the service will run with must pass before anything changes.
"$bin" check-config --config "$ETC/tentacle.toml"
printf '%s\n' "$VERSION" > "$UNFINISHED"
sync "$UNFINISHED"
put 0644 "$unit_src" "$UNIT_DIR/tentacle.service"
if [ "$pikvm" -eq 1 ]; then
  install -d -m 0755 "$UNIT_DIR/tentacle.service.d"
  put 0644 "$dropin_src" "$UNIT_DIR/tentacle.service.d/pikvm.conf"
fi
# tentacle-act and the Docker proxy only where someone installed them; nothing
# is enabled or started.
for x in tentacle-act@.service tentacle-act.socket \
  docker-events-proxy.socket docker-events-proxy.service; do
  [ ! -f "$UNIT_DIR/$x" ] || put 0644 "$here/$x" "$UNIT_DIR/$x"
done
[ ! -f "$ACT" ] || put 0755 "$act_bin" "$ACT"
# Last: from here `tentacle --version` says the new version.
put 0755 "$bin" "$PREFIX/tentacle"
rm -f "$UNFINISHED"

# ---- 5. Enable (not start). ----
systemctl daemon-reload
systemctl enable tentacle.service
# FT-1356: tell the running Tentacle an update is going on (unix seconds).
# Kora then stays quiet about the stop timeouts and collector stalls an
# update makes, for ten minutes only; it never hides another fault.
# Best effort: no marker only means no quiet.
date +%s > /run/tentacle-update 2>/dev/null && chmod 0644 /run/tentacle-update || true
# FT-1367: the same news, with who, what, which units and an end that
# always comes (ten minutes), for the Tentacle to read. Root writes it, in a
# folder only root can write; the Tentacle believes nothing else. Best effort.
_now=$(date +%s)
printf 'tentacle-planned/1\nwho=install\nwhat=update\nunits=tentacle.service\nstart=%s\nend=%s\n' "$_now" "$((_now + 600))" > /run/tentacle-planned.new 2>/dev/null \
  && chmod 0644 /run/tentacle-planned.new && mv -f /run/tentacle-planned.new /run/tentacle-planned || true
systemctl try-restart tentacle.service

echo
echo "Installed tentacle $VERSION and enabled tentacle.service. Before starting it:"
echo "  - check $ETC/tentacle.toml (device id, kora url) and the Kora key file it names"
if [ "$pikvm" -eq 1 ]; then
  echo "    (the root is read-only again: run rw first and ro after any change in /etc)"
  echo "  - accept the fingerprint keygen printed above in Kora"
  echo "    (again: sudo -u tentacle $PREFIX/tentacle pubkey --config $ETC/tentacle.toml)"
fi
echo "  - $PREFIX/tentacle check-config --config $ETC/tentacle.toml"
echo "  - systemctl start tentacle"
