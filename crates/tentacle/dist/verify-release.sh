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
#    First the tag is resolved to a commit, which must be on main.
# 2. Checks both with `gh attestation verify --signer-workflow --source-ref`
#    (they were built by this repo's release workflow from the tag
#    tentacle-v<version>) and the tarball against its one
#    line in SHA256SUMS with `sha256sum -c --strict`. The attestation must
#    name exactly that commit (--source-digest), the installer inside the
#    tarball must equal the file at it, and the tag must not have moved.
# 3. Prints the scp line and the install line for the device.
#
# Needs: bash, curl, sha256sum, and gh signed in. Installs nothing.
set -euo pipefail

# Pinned: equal to crates/tentacle/Cargo.toml's version (a test checks it).
VERSION=0.3.57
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
for c in curl sha256sum tar gh; do
  command -v "$c" > /dev/null || die "needs $c"
done

if [ -z "$out" ]; then
  out=$(mktemp -d)
else
  mkdir -p "$out"
  out=$(cd "$out" && pwd)
fi

# The tag is resolved to a commit once, as the fleet updater does: that commit
# must be on main, and every later check is against it.
resolve_tag() {
  gh api "repos/$REPO/commits/refs/tags/tentacle-v$VERSION" --jq .sha
}
commit=$(resolve_tag) || die "cannot resolve tentacle-v$VERSION"
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || die "tentacle-v$VERSION did not resolve to a commit"
on_main=$(gh api "repos/$REPO/compare/$commit...main" --jq .status) \
  || die "cannot tell whether tentacle-v$VERSION is on main"
case "$on_main" in
  ahead | identical) ;;
  *) die "tentacle-v$VERSION does not point at a commit on main" ;;
esac

f="tentacle-$VERSION-$target.tar.gz"
base="https://github.com/$REPO/releases/download/tentacle-v$VERSION"
echo "Downloading $f into $out"
curl -fsSL -o "$out/$f" "$base/$f"
curl -fsSL -o "$out/SHA256SUMS" "$base/SHA256SUMS"

# Provenance of both files, then the tarball's one checksum line.
for x in "$f" SHA256SUMS; do
  gh attestation verify "$out/$x" -R "$REPO" \
    --signer-workflow "$REPO/$WORKFLOW" \
    --source-ref "refs/tags/tentacle-v$VERSION" \
    --source-digest "$commit"
done
f_re=${f//./\\.}
grep -E "^[0-9a-f]{64}  $f_re\$" "$out/SHA256SUMS" > "$out/one.sum" || true
[ "$(wc -l < "$out/one.sum")" -eq 1 ] \
  || die "SHA256SUMS must hold exactly one line for $f"
(cd "$out" && sha256sum -c --strict one.sum)
rm -f "$out/one.sum"

# The installer inside the tarball is the one in git at that commit.
case "$target" in
  aarch64-apple-darwin) installer=dist/macos/install.sh ;;
  *) installer=dist/install.sh ;;
esac
want=$(gh api -H "Accept: application/vnd.github.raw" \
  "repos/$REPO/contents/crates/tentacle/$installer?ref=$commit" | sha256sum | cut -d' ' -f1) \
  || die "cannot read $installer at tentacle-v$VERSION"
got=$(tar -xzOf "$out/$f" "tentacle-$VERSION-$target/$installer" | sha256sum | cut -d' ' -f1) \
  || die "$installer is not in $f"
[ "$got" = "$want" ] || die "$installer in $f differs from the one at tentacle-v$VERSION"

[ "$(resolve_tag)" = "$commit" ] || die "tentacle-v$VERSION moved during the checks"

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
