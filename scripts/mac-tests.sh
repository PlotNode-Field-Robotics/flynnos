#!/bin/bash
# The Mac tests, run by hand on a Mac (FT-1693): the project lead runs them
# before each Tentacle release, in place of CI jobs on GitHub's Mac runners.
#
#   scripts/mac-tests.sh [--all] [--dry-run] COMMIT-OR-TAG WORK-FOLDER
#
# Tests COMMIT-OR-TAG (it must be in this clone: `git fetch --tags` first) of
# the crates tentacle, kora-core and kora, or with --all of the whole
# workspace. WORK-FOLDER must be outside the repo. What the script makes is in
# it and is reused next time:
#   src/     a detached git worktree of this repo (reset on every run)
#   target/  its own cargo build folder
#   home/    the HOME the tests see
#   logs/    one log per run
# One run at a time per work folder (.lock/).
# Cargo and rustup are the real user's: CARGO_HOME and RUSTUP_HOME are not
# moved, so cargo reads its real config and credentials and downloads crates
# there. The tests get the HOME above, without FLYNNOS_*, TENTACLE_*, XDG_* and
# the usual token variables; this is not a sandbox. Nothing is installed and
# sudo is never used.
# MAC_TESTS_JOBS sets the number of compile jobs (default 4).
#
# Exit code: 0 all passed; 1 a test failed, the build failed or no test ran;
# 2 it did not start (bad arguments, not a Mac, low disk, no toolchain, the
# work folder is refused or in use).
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

# git must go by the folder it is given, not by an inherited setting.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR

repo=$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel) || die "this script is not in a git clone"
# The folder with the clone's .git, which every worktree of it shares.
common_dir() {
  (cd "$1" && cd "$(git rev-parse --git-common-dir)" && pwd -P)
}
common=$(common_dir "$repo") || die "cannot find the git folder of $repo"
sha=$(git -C "$repo" rev-parse --verify --quiet "$ref^{commit}") \
  || die "no commit or tag '$ref' in this clone (git fetch --tags first)"

case "$work" in
  /*) ;;
  *) work=$PWD/$work ;;
esac
case "$work/" in
  */../*) die "give the work folder without '..'" ;;
esac

# Free space where the work folder is, or will be.
at=$work
while [ ! -d "$at" ]; do
  at=$(dirname "$at")
done
# Not the repo and not inside it: this checkout, or the clone's main one. -ef
# compares the folders themselves, whatever the spelling or the links.
p=$(cd "$at" && pwd -P)
while :; do
  if [ "$p" -ef "$repo" ] || [ "$p" -ef "$common" ] \
    || { [ "${common##*/}" = .git ] && [ "$p" -ef "${common%/.git}" ]; }; then
    die "the work folder must be outside the repo"
  fi
  [ "$p" != / ] || break
  p=$(dirname "$p")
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

mkdir -p "$work" || die "cannot make $work"
work=$(cd "$work" && pwd -P)
src=$work/src

# One run at a time: two would check out under each other.
lock=$work/.lock
beat=
held=0
# wait takes bash's "Terminated" notice with it.
stop_beat() {
  [ -n "$beat" ] || return 0
  kill "$beat" 2> /dev/null || true
  wait "$beat" 2> /dev/null || true
  beat=
}
cleanup() {
  stop_beat
  [ "$held" = 0 ] || rm -rf "$lock"
}
trap cleanup EXIT
if ! mkdir "$lock" 2> /dev/null; then
  pid=$(cat "$lock/pid" 2> /dev/null) || pid=
  # No pid yet means another run is just starting.
  if [ -z "$pid" ] || kill -0 "$pid" 2> /dev/null; then
    die "another run holds $lock (pid ${pid:-unknown})"
  fi
  # Its owner is gone. Only one run may take it over.
  mkdir "$lock.takeover" 2> /dev/null || die "another run is taking over $lock (or remove $lock.takeover)"
  if [ "$(cat "$lock/pid" 2> /dev/null)" != "$pid" ]; then
    rmdir "$lock.takeover"
    die "another run holds $lock"
  fi
  echo "$$" > "$lock/pid"
  rmdir "$lock.takeover"
else
  echo "$$" > "$lock/pid"
fi
held=1

# Before anything in src/ is reset or cleaned: the marker says the work folder
# is ours, and src is its own folder and a linked worktree of this repo.
if [ -e "$src" ] || [ -L "$src" ]; then
  [ -f "$work/.mac-tests" ] || die "$src exists and $work was not made by this script"
  [ ! -L "$src" ] || die "$src is a symlink"
  top=$(git -C "$src" rev-parse --show-toplevel 2> /dev/null) || die "$src is not a git worktree"
  [ "$(cd "$top" && pwd -P)" = "$(cd "$src" && pwd -P)" ] || die "$src is not the top of its own worktree"
  [ "$(common_dir "$src")" -ef "$common" ] || die "$src is a worktree of another repo"
  own=$(cd "$src" && cd "$(git rev-parse --git-dir)" && pwd -P)
  [ ! "$own" -ef "$common" ] || die "$src is a main checkout, not a linked worktree"
  git -C "$src" checkout --quiet --force --detach "$sha" || die "cannot check out $sha in $src"
  git -C "$src" clean --quiet -fd
else
  # A deleted work folder leaves git's entry for this one path: replace that
  # entry only (no prune, which would touch other worktrees).
  list=$(git -C "$repo" worktree list --porcelain)
  force=
  if grep -Fxq "worktree $src" <<< "$list"; then
    force=--force
  fi
  git -C "$repo" worktree add --quiet ${force:+"$force"} --detach "$src" "$sha" || die "cannot make the worktree $src"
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
for v in $(compgen -e); do
  case "$v" in
    FLYNNOS_* | TENTACLE_* | XDG_* | AWS_* | *_API_KEY | GITHUB_TOKEN | GH_TOKEN | \
      CARGO_REGISTRY_TOKEN | CARGO_REGISTRIES_*_TOKEN | SSH_AUTH_SOCK) unset "$v" ;;
  esac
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
  # sleep outlives the kill below: it must not hold our output open.
  while sleep 60 > /dev/null 2>&1; do
    echo "  still running: $(grep -c '^test result:' "$log" || true) test programs done, $(wc -l < "$log" | tr -d ' ') log lines"
  done
) &
beat=$!

status=0
(cd "$src" && nice -n 10 cargo test "$@" --locked --no-fail-fast) > "$log" 2>&1 < /dev/null || status=$?

stop_beat

# What was tested must still be what was asked for.
changed=
if [ "$(git -C "$src" rev-parse HEAD)" != "$sha" ]; then
  changed="src/ is no longer at $sha"
elif ! dirty=$(git -C "$src" status --porcelain --untracked-files=no) || [ -n "$dirty" ]; then
  changed="tracked files in src/ changed during the run"
fi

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

if [ -n "$changed" ]; then
  echo "result:  FAILED ($changed)"
  exit 1
fi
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
