#!/usr/bin/env bash
# CI check for the Tentacle's NixOS module (FT-1239): inside a pinned Nix
# container, (1) parse tentacle.nix, (2) check the sample pin file's shape, and
# (3) evaluate the module with a pinned nixpkgs: enabled, it must give the
# service, its user and a fetchurl-pinned binary. Nothing is built or
# downloaded except nixpkgs' source for the evaluation.
#
#   bash scripts/check-tentacle-nixos.sh
set -euo pipefail

dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/../crates/tentacle/dist/nixos" && pwd)
# nixos/nix 2.36.1, the multi-arch index
image='docker.io/nixos/nix@sha256:c6d705b3a31501522d4492c4c136d785618a593ea0f30a6be1cbf3e5d8e0fc90'
# nixos-26.11
rev=278fc0985ac9e8660f513971a9192699f0b63dd1

# the pin file: version, repo and one 64-hex sha256 per architecture
python3 - "$dir/tentacle-pin.json" << 'PY'
import json, re, sys
p = json.load(open(sys.argv[1]))
assert re.fullmatch(r"\d+\.\d+\.\d+", p["version"]), "version"
assert re.fullmatch(r"[A-Za-z0-9._-]+/[A-Za-z0-9._-]+", p["repo"]), "repo"
for a in ("x86_64-linux", "aarch64-linux"):
    assert re.fullmatch(r"[0-9a-f]{64}", p[a]["sha256"]), a
assert set(p) == {"version", "repo", "x86_64-linux", "aarch64-linux"}, "keys"
PY

docker run --rm -v "$dir:/n:ro" -e REV="$rev" "$image" sh -euc '
  nix-instantiate --parse /n/tentacle.nix > /dev/null
  echo "parsed tentacle.nix"
  for system in x86_64-linux aarch64-linux; do
    out=$(nix-instantiate --eval --strict --json \
      -I "nixpkgs=https://github.com/NixOS/nixpkgs/archive/$REV.tar.gz" -E "
        let
          eval = import <nixpkgs/nixos/lib/eval-config.nix> {
            system = \"$system\";
            modules = [
              /n/tentacle.nix
              { services.tentacle = { enable = true; configFile = /n/tentacle-pin.json; }; }
            ];
          };
          c = eval.config;
        in {
          user = c.users.users.tentacle.isSystemUser;
          execStart = builtins.unsafeDiscardStringContext c.systemd.services.tentacle.serviceConfig.ExecStart;
          version = c.services.tentacle.package.version;
          # the source is a fixed-output fetch: the pin is the only trust
          fixed = c.services.tentacle.package.src.outputHashAlgo;
        }")
    echo "$system: $out"
    case "$out" in
      *\"user\":true*\"version\":\"*) ;;
      *) echo "unexpected module result for $system" >&2; exit 1 ;;
    esac
    case "$out" in *\"fixed\":\"sha256\"*) ;; *) echo "the source is not a sha256 fetch" >&2; exit 1 ;; esac
    case "$out" in *"/bin/tentacle --config /etc/tentacle/tentacle.toml"*) ;; *) echo "wrong ExecStart" >&2; exit 1 ;; esac
  done
'
echo "tentacle nixos module: ok"
