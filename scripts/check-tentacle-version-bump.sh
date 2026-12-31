#!/usr/bin/env bash
# Fail a pull request that changes code the Tentacle ships without bumping the
# Tentacle's version (FT-1159). A release is cut only when
# crates/tentacle/Cargo.toml's version moves, so a fix merged without a bump
# reaches no device (FT-1118: #765 sat on main for a day).
#
#   scripts/check-tentacle-version-bump.sh BASE_SHA
#
# The changed files are those since the merge base of BASE_SHA and HEAD, so
# what landed on the base after the branch left it is not counted against the
# branch. The versions are compared with BASE_SHA itself: a bump the base has
# already released is no bump. Needs history back to the merge base.
# Code the Tentacle ships: crates/tentacle,
# crates/tentacle-act and crates/kora-core (compiled into the binary), minus
# tests, docs and the dist/nixos sample. A PR that really needs no release
# (a kora-core change only the Kora server uses) carries the label
# `no-tentacle-release`; the workflow then sets NO_RELEASE=1.
set -euo pipefail

base=${1:-}
[ -n "$base" ] || { echo "usage: $0 BASE_SHA" >&2; exit 2; }

version_of() { sed -n 's/^version = "\(.*\)"$/\1/p' | head -n 1; }

fork=$(git merge-base "$base" HEAD) || {
  echo "::error::no merge base of $base and HEAD: fetch the full history (fetch-depth: 0)" >&2
  exit 2
}
changed=$(git diff --no-renames --name-only "$fork" HEAD)
code=$(grep -E '^crates/(tentacle|tentacle-act|kora-core)/' <<< "$changed" \
  | grep -vE '^crates/[^/]+/(tests/|README\.md$|.*\.md$)' \
  | grep -vE '^crates/tentacle/dist/nixos/' || true)

if [ -z "$code" ]; then
  echo "no Tentacle code changed: no version bump needed"
  exit 0
fi

old=$(git show "$base:crates/tentacle/Cargo.toml" | version_of)
new=$(version_of < crates/tentacle/Cargo.toml)
[ -n "$old" ] && [ -n "$new" ] || { echo "cannot read the Tentacle version" >&2; exit 2; }

if [ "$old" != "$new" ] && [ "$(printf '%s\n%s\n' "$old" "$new" | sort -V | tail -n 1)" = "$new" ]; then
  # FT-1287: the Home Assistant app bundles the Tentacle, built from the same
  # commit. A Tentacle release that leaves the app's version alone publishes
  # no new app image, so Home Assistant never gets an update to approve.
  app_old=$(git show "$base:addons/tentacle/config.yaml" 2>/dev/null | sed -n 's/^version: "\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' | head -n 1) || true
  app_new=$(sed -n 's/^version: "\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' addons/tentacle/config.yaml 2>/dev/null | head -n 1) || true
  if [ -n "$app_old" ] && { [ "$app_old" = "$app_new" ] || [ "$(printf '%s\n%s\n' "$app_old" "$app_new" | sort -V | tail -n 1)" != "$app_new" ]; }; then
    {
      echo "::error::The Tentacle went $old -> $new but the Home Assistant app (addons/tentacle/config.yaml) is still version $app_old."
      echo "The app bundles the Tentacle; without a new app version no app image is published and Home Assistant never gets this release (FT-1287)."
      echo "Bump 'version:' in addons/tentacle/config.yaml in the same pull request."
    } >&2
    exit 1
  fi
  echo "Tentacle code changed and the version went $old -> $new, app $app_old -> $app_new: ok"
  exit 0
fi

if [ "${NO_RELEASE:-0}" = 1 ]; then
  echo "Tentacle code changed, version still $old, but the PR has the no-tentacle-release label: ok"
  exit 0
fi

{
  echo "::error::Tentacle code changed but crates/tentacle/Cargo.toml is version $new, not above the base's $old."
  echo "A release is cut only when that version goes up, so this change would reach no device."
  echo "Bump the version in crates/tentacle/Cargo.toml and the VERSION pin in crates/tentacle/dist/install.sh and verify-release.sh (and Cargo.lock),"
  echo "or, if no release is needed, add the label no-tentacle-release to the PR and re-run this check."
  echo "Changed files that count:"
  sed 's/^/  /' <<< "$code"
} >&2
exit 1
