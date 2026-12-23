#!/bin/bash
# The Mac tests, run by hand on a Mac (FT-1693): the project lead runs them
# before each Tentacle release, in place of CI jobs on GitHub's Mac runners.
#
#   scripts/mac-tests.sh [--all] [--dry-run] COMMIT-OR-TAG WORK-FOLDER
#
# Tests COMMIT-OR-TAG (it must be in this clone: `git fetch --tags` first) of
# the crates tentacle, kora-core and kora, or with --all of the whole
# workspace. Everything it makes is in WORK-FOLDER and is reused next time:
#   src/     a detached git worktree of this repo (reset on every run)
#   target/  its own cargo build folder
#   home/    the HOME the tests see
#   logs/    one log per run
# Cargo and rustup are the real user's (CARGO_HOME, RUSTUP_HOME). Nothing is
# installed, sudo is never used and the real HOME's settings are not read.
# MAC_TESTS_JOBS sets the number of compile jobs (default 4).
#
# Exit code: 0 all passed; 1 a test failed, the build failed or no test ran;
# 2 it did not start (bad arguments, not a Mac, low disk, no toolchain).
set -euo pipefail

MIN_FREE_GB=30

die() {
  echo "mac-tests: $*" >&2
  exit 2
}

usage() {
  echo "usage: scripts/mac-tests.sh [--all] [--dry-run] COMMIT-OR-TAG WORK-FOLDER" >&2
  exit 2
}

all=0
dry=0
ref=
work=
for a in "$@"; do
  case "$a" in
    --all) all=1 ;;
    --dry-run) dry=1 ;;
    -*) usage ;;
    *)
      if [ -z "$ref" ]; then
        ref=$a
      elif [ -z "$work" ]; then
        work=$a
      else
        usage
      fi
      ;;
  esac
done
[ -n "$ref" ] && [ -n "$work" ] || usage

[ "$(uname -s)" = Darwin ] || die "this is not a Mac"
[ "$(id -u)" != 0 ] || die "do not run this as root"

repo=$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel) || die "this script is not in a git clone"
sha=$(git -C "$repo" rev-parse --verify --quiet "$ref^{commit}") \
  || die "no commit or tag '$ref' in this clone (git fetch --tags first)"

case "$work" in
  /*) ;;
  *) work=$PWD/$work ;;
esac

# Free space where the work folder is, or will be.
at=$work
while [ ! -d "$at" ]; do
  at=$(dirname "$at")
done
free_kb=$(df -Pk "$at" | awk 'NR == 2 { print $4 }')
[ "$free_kb" -ge $((MIN_FREE_GB * 1024 * 1024)) ] \
  || die "only $((free_kb / 1024 / 1024)) GB free at $at, need $MIN_FREE_GB"

real_cargo_home=${CARGO_HOME:-$HOME/.cargo}
real_rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
jobs=${MAC_TESTS_JOBS:-4}
src=$work/src

if [ "$all" = 1 ]; then
  set -- --workspace
else
  set -- -p tentacle -p kora-core -p kora
fi

if [ "$dry" = 1 ]; then
  echo "dry run: nothing is made or changed"
  echo "commit:   $sha ($ref)"
  echo "worktree: $src"
  echo "target:   $work/target"
  echo "HOME:     $work/home"
  echo "command:  nice -n 10 cargo test $* --locked --no-fail-fast (jobs: $jobs)"
  exit 0
fi

# The marker says this folder is ours: only then is src/ reset and cleaned.
if [ -e "$src" ]; then
  [ -f "$work/.mac-tests" ] || die "$src exists and $work was not made by this script"
  git -C "$src" checkout --quiet --force --detach "$sha" || die "cannot check out $sha in $src"
  git -C "$src" clean --quiet -fd
else
  mkdir -p "$work"
  git -C "$repo" worktree add --quiet --detach "$src" "$sha" || die "cannot make the worktree $src"
  : > "$work/.mac-tests"
fi
mkdir -p "$work/home" "$work/target" "$work/logs"

# rustup would fetch a missing toolchain by itself: refuse instead.
channel=$(sed -n 's/^channel *= *"\(.*\)"$/\1/p' "$src/rust-toolchain.toml")
if [ -n "$channel" ]; then
  installed=$(RUSTUP_HOME=$real_rustup_home CARGO_HOME=$real_cargo_home RUSTUP_AUTO_INSTALL=0 \
    "$real_cargo_home/bin/rustup" toolchain list 2> /dev/null) || installed=
  grep -q "^$channel-" <<< "$installed" \
    || die "Rust $channel is not installed for this user (nothing is installed by this script)"
fi

# Settings of the real user must not reach the tests.
for v in $(env | sed -n 's/^\(FLYNNOS_[A-Za-z0-9_]*\)=.*/\1/p;s/^\(XDG_[A-Za-z0-9_]*\)=.*/\1/p'); do
  unset "$v"
done
export HOME=$work/home
export CARGO_HOME=$real_cargo_home
export RUSTUP_HOME=$real_rustup_home
export RUSTUP_AUTO_INSTALL=0
export PATH=$real_cargo_home/bin:$PATH
export CARGO_TARGET_DIR=$work/target
export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export CARGO_BUILD_JOBS=$jobs
export CARGO_TERM_COLOR=never
export FLYNNOS_REQUIRE_EXEC=1

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$src/crates/tentacle/Cargo.toml" | head -1)
log=$work/logs/${sha:0:12}-$(date -u +%Y%m%dT%H%M%SZ).log
echo "testing $sha (tentacle $version); log: $log"

# A line a minute, so a long build or test is seen to move.
(
  while sleep 60; do
    echo "  still running: $(grep -c '^test result:' "$log" || true) test programs done, $(wc -l < "$log" | tr -d ' ') log lines"
  done
) &
beat=$!
trap 'kill "$beat" 2> /dev/null || true' EXIT

status=0
(cd "$src" && nice -n 10 cargo test "$@" --locked --no-fail-fast) > "$log" 2>&1 < /dev/null || status=$?

kill "$beat" 2> /dev/null || true

read -r passed failed ignored << COUNTS
$(awk '/^test result: / { p += $4; f += $6; i += $8 } END { print p + 0, f + 0, i + 0 }' "$log")
COUNTS
names=$(sed -n 's/^test \(.*\) \.\.\. FAILED$/\1/p;s/^---- \(.*\) stdout ----$/\1/p' "$log" | sort -u)

echo
echo "commit:  $sha"
echo "version: $version"
echo "passed:  $passed"
echo "failed:  $failed"
echo "ignored: $ignored"
if [ -n "$names" ]; then
  echo "failing tests:"
  while IFS= read -r name; do
    echo "  $name"
  done <<< "$names"
fi
echo "log:     $log"

if [ "$failed" -gt 0 ]; then
  echo "result:  FAILED"
  exit 1
fi
if [ "$status" != 0 ]; then
  echo "result:  FAILED (cargo exit $status: a build error or a test program that died); end of the log:"
  tail -n 30 "$log"
  exit 1
fi
if [ $((passed + failed)) = 0 ]; then
  echo "result:  FAILED (no test ran)"
  exit 1
fi
echo "result:  ok"
