# The Tentacle on NixOS (FT-1239)

Files: `tentacle.nix` (the module), `tentacle-pin.json` (a sample pin).

## One-time setup on the machine

In the flake's directory (`/etc/nixos`, a git repository):

1. Copy `tentacle.nix` and `tentacle-pin.json` there, add `./tentacle.nix` to the host's `imports`, and set
   `services.tentacle = { enable = true; configFile = ./tentacle.toml; koraPubFile = ./kora.pub; };`
2. `git add tentacle.nix tentacle-pin.json tentacle.toml kora.pub` and commit (a flake sees only tracked files).
3. `sudo nixos-rebuild switch --flake /etc/nixos#<host>`.

The binary is the release's static musl build fetched with `pkgs.fetchurl`; Nix refuses it if its sha256 is not the pin's. There is no library patching.

## Each update (ARCADE's `tentacle-fleet`, over SSH)

1. `git status --porcelain` in `/etc/nixos` must be empty. Otherwise it stops, files a ticket for Flynn, and changes nothing: it never rebuilds half-finished edits.
2. Writes the new version and the two tarball hashes into `tentacle-pin.json`. Nothing else changes (`fetchurl` leaves `flake.lock` alone).
3. `nixos-rebuild build --flake /etc/nixos#<host>`. A wrong hash or a bad config fails here and the machine is untouched (the pin is put back with `git checkout`).
4. `nixos-rebuild switch`: atomic, a new generation.
5. Health check as everywhere else (service active, version, Kora heartbeat).
6. Healthy: commit `tentacle-pin.json` to the local repo. Not healthy: `nixos-rebuild switch --rollback`, `git checkout -- tentacle-pin.json`, a ticket. The older generation also stays in the boot menu.

The host name is the device's name in FlynnOS, lower case (`Falcon` is `#falcon`). The CI check `scripts/check-tentacle-nixos.sh` parses and evaluates the module in a pinned Nix container.

The updater's dirty-tree check (`nix_dirty`) ignores `tentacle-pin.json`, because the updater owns that file. So an uncommitted hand edit to only that file does not stop an update, and the next update overwrites it. Change the pin through the updater, not by hand.

The updater changes only `tentacle-pin.json`. A change to `tentacle.nix`
itself (FT-1574: `/home` read-only instead of hidden, the system path for
`zpool`) reaches the machine only when the file is copied into `/etc/nixos`,
committed and switched.
