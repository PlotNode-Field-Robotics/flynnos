#!/usr/bin/env bash
# Verify a Tentacle release on a trusted machine (FT-826).
#
#   bash verify-release.sh [--version V] [--target T] [--out DIR]
#
# For a device with no signed-in gh (the PiKVM): run this on a machine that
# has gh, then copy the two verified files to the device and run install.sh
# there with --tarball, --sums and --attested-elsewhere. The device checks the
# checksum again itself.
#
# 1. Downloads the release tarball for the target and SHA256SUMS into DIR
#    (default: a new temp folder).
# 2. Checks both with `gh attestation verify --signer-workflow --source-ref`
#    (they were built by this repo's release workflow from the tag
#    tentacle-v<version>) and the tarball against its one
#    line in SHA256SUMS with `sha256sum -c --strict`.
# 3. Prints the scp line and the install line for the device.
#
# Needs: bash, curl, sha256sum, and gh signed in. Installs nothing.
set -euo pipefail

# Pinned: equal to crates/tentacle/Cargo.toml's version (a test checks it).
VERSION=0.3.41
REPO=PlotNode-Field-Robotics/flynnos
WORKFLOW=.github/workflows/tentacle-release.yml

usage() {
  echo "usage: bash verify-release.sh [--version V] [--target T] [--out DIR]" >&2
  echo "  T: aarch64-unknown-linux-musl (default, the PiKVM), x86_64-unknown-linux-musl" >&2
  echo "     or aarch64-apple-darwin (a Mac: dist/macos/install.sh)" >&2
  exit 2
}

die() {
  echo "verify-release.sh: $*" >&2
  exit 1
}

target=aarch64-unknown-linux-musl
out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      [ $# -ge 2 ] || usage
      VERSION=$2
      shift
      ;;
    --target)
      [ $# -ge 2 ] || usage
      target=$2
      shift
      ;;
    --out)
      [ $# -ge 2 ] || usage
      out=$2
      shift
      ;;
    -h | --help) usage ;;
    *) usage ;;
  esac
  shift
done

[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3"
case "$target" in
  x86_64-unknown-linux-musl | aarch64-unknown-linux-musl | aarch64-apple-darwin) ;;
  *) die "no release for target $target" ;;
esac
for c in curl sha256sum gh; do
  command -v "$c" > /dev/null || die "needs $c"
done

if [ -z "$out" ]; then
  out=$(mktemp -d)
else
  mkdir -p "$out"
  out=$(cd "$out" && pwd)
fi

f="tentacle-$VERSION-$target.tar.gz"
base="https://github.com/$REPO/releases/download/tentacle-v$VERSION"
echo "Downloading $f into $out"
curl -fsSL -o "$out/$f" "$base/$f"
curl -fsSL -o "$out/SHA256SUMS" "$base/SHA256SUMS"

# Provenance of both files, then the tarball's one checksum line.
for x in "$f" SHA256SUMS; do
  gh attestation verify "$out/$x" -R "$REPO" \
    --signer-workflow "$REPO/$WORKFLOW" \
    --source-ref "refs/tags/tentacle-v$VERSION"
done
f_re=${f//./\\.}
grep -E "^[0-9a-f]{64}  $f_re\$" "$out/SHA256SUMS" > "$out/one.sum" || true
[ "$(wc -l < "$out/one.sum")" -eq 1 ] \
  || die "SHA256SUMS must hold exactly one line for $f"
(cd "$out" && sha256sum -c --strict one.sum)
rm -f "$out/one.sum"

echo
echo "Verified $f and SHA256SUMS (attestation and checksum). Copy them to the device:"
if [ "$target" = aarch64-apple-darwin ]; then
  echo "  scp $out/$f $out/SHA256SUMS USER@MAC:/tmp/"
  echo "then, on the Mac, from a copy of the dist/macos/ folder:"
  echo "  sudo bash dist/macos/install.sh --config tentacle.toml --kora-pub kora.pub \\"
  echo "    --tarball /tmp/$f --sums /tmp/SHA256SUMS --attested-elsewhere"
  exit 0
fi
echo "  scp $out/$f $out/SHA256SUMS root@DEVICE:/root/"
echo "then, on the device, from a copy of the dist/ folder:"
echo "  sudo bash dist/install.sh --pikvm --config tentacle.toml --kora-pub kora.pub \\"
echo "    --tarball /root/$f --sums /root/SHA256SUMS --attested-elsewhere"
