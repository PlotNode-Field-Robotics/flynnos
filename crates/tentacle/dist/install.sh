#!/usr/bin/env bash
# Install the Tentacle from a GitHub release (FT-826).
#
#   sudo bash install.sh [--pikvm] [--config FILE] [--kora-pub FILE] [--version V]
#
# Run it from a copy of this dist/ folder (it installs the unit, the drop-in
# and the example config from next to itself) on the device, as root.
#
# 1. Downloads the pinned release tarball and SHA256SUMS into a temp folder.
# 2. Checks both with `gh attestation verify --signer-workflow` (they were
#    built by this repo's release workflow) and the tarball against its one
#    line in SHA256SUMS. Nothing is unpacked before both pass.
# 3. Installs the binary to /usr/local/bin, the unit, and the config
#    (--config FILE, else the example; an existing config is always kept),
#    and Kora's public key (--kora-pub FILE) if /etc/tentacle has none.
# 4. Makes the tentacle user if it is missing.
# 5. Enables the unit. It does not start it; an upgrade restarts it only if
#    it was already running.
#
# --pikvm: the PiKVM's root is read-only. The install runs inside `rw` ...
# `ro` (a trap runs `ro` on every exit, error or not), adds the PiKVM drop-in
# (state and spool on tmpfs under /run/tentacle) and the sysusers.d file, and
# writes the device key once with `tentacle keygen --out
# /etc/tentacle/device.key` if there is none (owner tentacle, mode 0600).
#
# It never installs or enables tentacle-act, and never touches kvmd.
# Needs: bash, curl, sha256sum, tar, systemctl, and gh signed in.
set -euo pipefail

# Pinned: equal to crates/tentacle/Cargo.toml's version (a test checks it).
VERSION=0.1.0
REPO=PlotNode-Field-Robotics/flynnos
WORKFLOW=.github/workflows/tentacle-release.yml

PREFIX=/usr/local/bin
ETC=/etc/tentacle
UNIT_DIR=/etc/systemd/system
KEY=$ETC/device.key

usage() {
  echo "usage: sudo bash install.sh [--pikvm] [--config FILE] [--kora-pub FILE] [--version V]" >&2
  exit 2
}

pikvm=0
config_src=""
kora_pub_src=""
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
    -h | --help) usage ;;
    *) usage ;;
  esac
  shift
done

die() {
  echo "install.sh: $*" >&2
  exit 1
}

[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3"
[ "$(id -u)" -eq 0 ] || die "run as root (sudo bash install.sh ...)"
[ "$(uname -s)" = Linux ] || die "the Tentacle runs on Linux only"
case "$(uname -m)" in
  x86_64) target=x86_64-unknown-linux-musl ;;
  aarch64 | arm64) target=aarch64-unknown-linux-musl ;;
  *) die "no release for $(uname -m)" ;;
esac

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
unit_src=$here/tentacle.service
if [ "$pikvm" -eq 1 ]; then
  default_config=$here/pikvm/tentacle.pikvm.toml
  dropin_src=$here/pikvm/tentacle.service.d/pikvm.conf
  sysusers_src=$here/pikvm/sysusers.d/tentacle.conf
  for f in "$dropin_src" "$sysusers_src"; do
    [ -f "$f" ] || die "missing $f (run from a copy of the dist/ folder)"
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

for c in curl sha256sum tar systemctl gh; do
  command -v "$c" > /dev/null || die "needs $c"
done

work=$(mktemp -d)
cleanup() {
  rm -rf "$work"
}
trap cleanup EXIT
# A signal exits through the EXIT trap too (on a PiKVM that runs ro).
trap 'exit 130' INT TERM HUP

# ---- 1. Download into the temp folder. ----
f="tentacle-$VERSION-$target.tar.gz"
base="https://github.com/$REPO/releases/download/tentacle-v$VERSION"
echo "Downloading $f"
curl -fsSL -o "$work/$f" "$base/$f"
curl -fsSL -o "$work/SHA256SUMS" "$base/SHA256SUMS"

# ---- 2. Verify: provenance, then the one checksum line. ----
for x in "$f" SHA256SUMS; do
  gh attestation verify "$work/$x" -R "$REPO" \
    --signer-workflow "$REPO/$WORKFLOW"
done
grep -E "^[0-9a-f]{64}  $f\$" "$work/SHA256SUMS" > "$work/one.sum" || true
[ "$(wc -l < "$work/one.sum")" -eq 1 ] \
  || die "SHA256SUMS must hold exactly one line for $f"
(cd "$work" && sha256sum -c --strict one.sum)

# Only now unpack.
tar -C "$work" -xzf "$work/$f"
bin=$work/tentacle-$VERSION-$target/tentacle
[ -x "$bin" ] || die "the tarball has no tentacle binary"
"$bin" --version
# The new binary must accept the config before anything is installed.
"$bin" check-config --config "$config_src"

# ---- 3. Install (inside rw ... ro on a PiKVM). ----
if [ "$pikvm" -eq 1 ]; then
  ro_at_exit() {
    local rc=$?
    ro || echo "install.sh: ro failed; run ro by hand" >&2
    cleanup
    exit "$rc"
  }
  trap ro_at_exit EXIT
  rw
fi

install -m 0755 "$bin" "$PREFIX/tentacle"
install -m 0644 "$unit_src" "$UNIT_DIR/tentacle.service"
if [ "$pikvm" -eq 1 ]; then
  install -d -m 0755 "$UNIT_DIR/tentacle.service.d"
  install -m 0644 "$dropin_src" "$UNIT_DIR/tentacle.service.d/pikvm.conf"
  install -d -m 0755 /etc/sysusers.d
  install -m 0644 "$sysusers_src" /etc/sysusers.d/tentacle.conf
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
  install -m 0640 -o root -g tentacle "$config_src" "$ETC/tentacle.toml"
  echo "Installed $ETC/tentacle.toml from $(basename "$config_src")"
fi
if [ -n "$kora_pub_src" ]; then
  if [ -e "$ETC/kora.pub" ]; then
    echo "Kept the existing $ETC/kora.pub"
  else
    install -m 0644 "$kora_pub_src" "$ETC/kora.pub"
  fi
fi

# ---- The device key (PiKVM: written once, here, never by the service). ----
if [ "$pikvm" -eq 1 ]; then
  if [ -e "$KEY" ]; then
    echo "Kept the existing device key $KEY"
  else
    "$PREFIX/tentacle" keygen --out "$KEY"
  fi
  chown tentacle:tentacle "$KEY"
  chmod 0600 "$KEY"
fi

# ---- 5. Enable (not start). ----
systemctl daemon-reload
systemctl enable tentacle.service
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
