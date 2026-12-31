#!/bin/bash
# Runs INSIDE the pinned bookworm arm64 container: builds the workspace test
# executables and the soak example against glibc 2.36 (Debian 12), the oldest
# base the twins use, so one build runs on bookworm and trixie alike.
# Usage: build-in-bookworm.sh SRC_DIR OUT_DIR
#   SRC_DIR is a source checkout (mounted read-only is fine), OUT_DIR is writable.
# Result: OUT_DIR/release/deps/<name>-<hash> (one per test executable, the same
# layout cargo uses: tests find sibling binaries and the worker by their own path),
# OUT_DIR/release/<bin> (workspace binaries) and OUT_DIR/soak.
set -euxo pipefail
src=$1 out=$2
t0=$(date +%s)
# One line per phase with the seconds so far, so a slow build says where it is.
phase() { echo "::notice::build phase: $1 (+$(( $(date +%s) - t0 )) s)"; }
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends ca-certificates curl build-essential jq >/dev/null
# rustup, pinned by version and sha256.
curl -fsSL -o /tmp/rustup-init https://static.rust-lang.org/rustup/archive/1.29.3/aarch64-unknown-linux-gnu/rustup-init
echo "9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282  /tmp/rustup-init" | sha256sum -c -
chmod +x /tmp/rustup-init
channel=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$src/rust-toolchain.toml")
/tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "$channel" >/dev/null
export PATH=/root/.cargo/bin:$PATH
cd "$src"
phase "toolchain ready"
export CARGO_TARGET_DIR=/tmp/target
mkdir -p "$out/release/deps"
# json-render-diagnostics: the JSON on stdout lists the executables, and compiler
# errors still come out readable on stderr, so the job log shows why it failed.
cargo test --workspace --locked --release --no-run --message-format=json-render-diagnostics > /tmp/build.json
phase "test executables built"
jq -r 'select(.reason == "compiler-artifact" and .profile.test == true and .executable != null) | "\(.target.name) \(.executable)"' /tmp/build.json | sort -u > /tmp/tests.txt
[ -s /tmp/tests.txt ]
while read -r name exe; do
  # Keep cargo's own file name (<name>-<hash>): unique, and a bin's unit-test
  # harness (e.g. flynnos-preview-<hash>) can never shadow the real binary.
  cp "$exe" "$out/release/deps/$(basename "$exe")"
done < /tmp/tests.txt
# Tests that spawn a workspace binary (CARGO_BIN_EXE_*) use its absolute build path
# (/tmp/target/release/NAME): keep the binaries so the twins can put them there.
jq -r 'select(.reason == "compiler-artifact" and .profile.test == false and (.target.kind | index("bin")) and .executable != null) | .executable' /tmp/build.json | sort -u | while read -r exe; do cp "$exe" "$out/release/"; done
cargo build --workspace --locked --release --example soak
phase "soak built"
du -sh /tmp/target
cp /tmp/target/release/examples/soak "$out/soak"
ls -l "$out/release/deps" "$out/release" "$out/soak"
# sed reads to the end: head would close the pipe early and, with pipefail,
# could fail the script.
ldd --version | sed -n 1p
