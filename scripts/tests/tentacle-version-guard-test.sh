#!/usr/bin/env bash
# Tests for scripts/check-tentacle-version-bump.sh (FT-1159), on throwaway git
# repositories with synthetic files. Run from the repo root:
#   bash scripts/tests/tentacle-version-guard-test.sh
set -uo pipefail
S=$PWD/scripts/check-tentacle-version-bump.sh
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
fail=0
no() { echo "FAIL: $*"; fail=1; }

mkdir -p "$w/r" && cd "$w/r" || exit 1
git init -q .
git config user.email t@example.invalid && git config user.name t
mkdir -p crates/tentacle/src crates/tentacle/tests crates/kora-core/src crates/other
printf '[package]\nname = "tentacle"\nversion = "1.2.3"\n' > crates/tentacle/Cargo.toml
echo a > crates/tentacle/src/main.rs
echo a > crates/kora-core/src/lib.rs
echo a > crates/other/x.rs
git add -A && git commit -qm base && base=$(git rev-parse HEAD)

# 1. nothing relevant changed
echo b > crates/other/x.rs && git commit -qam other
bash "$S" "$base" > /dev/null 2>&1 || no "an unrelated change must pass"

# 2. tentacle source without a bump fails
echo b > crates/tentacle/src/main.rs && git commit -qam code
bash "$S" "$base" > /dev/null 2>&1 && no "code without a bump must fail"
NO_RELEASE=1 bash "$S" "$base" > /dev/null 2>&1 || no "the label (NO_RELEASE=1) must let it pass"

# 3. with a bump it passes
sed -i.bak 's/1.2.3/1.2.4/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak
git commit -qam bump
bash "$S" "$base" > /dev/null 2>&1 || no "a bump must pass"

# 4. a downgrade is not a bump
sed -i.bak 's/1.2.4/1.2.2/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak
git commit -qam down
bash "$S" "$base" > /dev/null 2>&1 && no "a lower version must fail"

# 5. 1.2.10 is higher than 1.2.9 (a version sort, not a text sort)
git reset -q --hard "$base"
sed -i.bak 's/1.2.3/1.2.9/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak && git commit -qam v9
base9=$(git rev-parse HEAD)
echo c > crates/kora-core/src/lib.rs
sed -i.bak 's/1.2.9/1.2.10/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak && git commit -qam v10
bash "$S" "$base9" > /dev/null 2>&1 || no "1.2.9 to 1.2.10 must pass"

# 6. kora-core source counts; tests and markdown do not
git reset -q --hard "$base"
echo c > crates/kora-core/src/lib.rs && git commit -qam core
bash "$S" "$base" > /dev/null 2>&1 && no "kora-core source without a bump must fail"
git reset -q --hard "$base"
echo c > crates/tentacle/tests/t.rs && echo c > crates/tentacle/README.md && git add -A && git commit -qm tests
bash "$S" "$base" > /dev/null 2>&1 || no "tests and markdown need no bump"

# 7. the Home Assistant app bundles the Tentacle (FT-1287): a bump needs an app bump
git reset -q --hard "$base"
mkdir -p addons/tentacle
printf 'name: App\nversion: "0.1.7"\nslug: x\n' > addons/tentacle/config.yaml
git add -A && git commit -qm app && baseapp=$(git rev-parse HEAD)
sed -i.bak 's/1.2.3/1.2.4/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak
git commit -qam bump-only
bash "$S" "$baseapp" > /dev/null 2>&1 && no "a Tentacle bump without an app bump must fail"
sed -i.bak 's/"0.1.7"/"0.1.8"/' addons/tentacle/config.yaml && rm addons/tentacle/config.yaml.bak
git commit -qam app-bump
bash "$S" "$baseapp" > /dev/null 2>&1 || no "a Tentacle bump with an app bump must pass"
sed -i.bak 's/"0.1.8"/"0.1.10"/' addons/tentacle/config.yaml && rm addons/tentacle/config.yaml.bak
git commit -qam app-ten
bash "$S" "$baseapp" > /dev/null 2>&1 || no "app 0.1.7 to 0.1.10 must pass (a version sort)"
sed -i.bak 's/"0.1.10"/"0.1.6"/' addons/tentacle/config.yaml && rm addons/tentacle/config.yaml.bak
git commit -qam app-down
bash "$S" "$baseapp" > /dev/null 2>&1 && no "a lower app version must fail"

# 8. a branch that is only behind the base is judged on its own changes
# side NAME: a new branch at the first commit; ahead: move the base on
side() { git checkout -q -B "$1" "$base"; }
ahead() {
  side main2
  echo m > crates/tentacle/src/main.rs
  sed -i.bak 's/1.2.3/1.2.4/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak
  git commit -qam released && tip=$(git rev-parse HEAD)
}
ahead
side behind
echo b > crates/other/x.rs && git commit -qam other
bash "$S" "$tip" > /dev/null 2>&1 || no "a branch behind a Tentacle release, with no Tentacle change, must pass"
echo c > crates/kora-core/src/lib.rs && git commit -qam core
bash "$S" "$tip" > /dev/null 2>&1 && no "code without a bump on a behind branch must fail"

# 9. the base already released this number: the same bump is not a new one
side same
echo c > crates/kora-core/src/lib.rs
sed -i.bak 's/1.2.3/1.2.4/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak
git commit -qam same-bump
bash "$S" "$tip" > /dev/null 2>&1 && no "a bump to the version the base already has must fail"
sed -i.bak 's/1.2.4/1.2.5/' crates/tentacle/Cargo.toml && rm crates/tentacle/Cargo.toml.bak
git commit -qam higher
bash "$S" "$tip" > /dev/null 2>&1 || no "a behind branch with a higher version than the base must pass"

# 10. no common history is an error, never a pass
git checkout -q --orphan lone && git commit -qm lone
bash "$S" "$tip" > /dev/null 2>&1 && no "no merge base must fail"

[ "$fail" -eq 0 ] && echo "tentacle-version-guard-test: ok"
exit "$fail"
