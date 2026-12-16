# tentacle

Kora's probe on each Linux device (FT-792). What it collects and how it runs is
in the crate table of the top-level `README.md`; the units and the example
config are in `dist/`.

## Releases

Devices install the Tentacle only from a GitHub release, by exact version and
checksum. Nothing is built on the device.

- The workflow `.github/workflows/tentacle-release.yml` builds static musl
  binaries of `tentacle` and `tentacle-act` for `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`. One file runs on Debian, Ubuntu, Arch ARM and
  NixOS alike.
- Each build is checked: no ELF interpreter and no shared libraries,
  `tentacle --version` matches, and `tentacle check-config` passes on every
  example config in `dist/`.
- A tag `tentacle-v<version>` (equal to this crate's version, on `main`) makes a
  release with one tarball per target, `SHA256SUMS` and a build provenance
  attestation. A release that already exists is never replaced: fix a release
  by tagging a new version.
- A manual run, or a pull request that changes the workflow, only builds and
  keeps the files as a workflow artifact.

To cut a release: bump `version` in `Cargo.toml` through a normal PR, then push
the tag `tentacle-v<version>` on the merged commit.

Each tarball `tentacle-<version>-<target>.tar.gz` holds `tentacle`,
`tentacle-act` and the `dist/` folder (units and example config). The installer
never installs or enables `tentacle-act` on its own.

## Install from a release

Pick the version and the target (`x86_64` or `aarch64`):

```sh
v=0.1.0
t=aarch64-unknown-linux-musl
base=https://github.com/PlotNode-Field-Robotics/flynnos/releases/download/tentacle-v$v
curl -fsSLO "$base/tentacle-$v-$t.tar.gz"
curl -fsSLO "$base/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS   # must print: OK
# Optional, where gh is installed: proves the file was built by this repo's workflow.
gh attestation verify "tentacle-$v-$t.tar.gz" --repo PlotNode-Field-Robotics/flynnos

tar -xzf "tentacle-$v-$t.tar.gz"
cd "tentacle-$v-$t"
sudo useradd --system --no-create-home --shell /usr/sbin/nologin tentacle
sudo install -m 0755 tentacle /usr/local/bin/tentacle
sudo install -m 0644 dist/tentacle.service /etc/systemd/system/tentacle.service
sudo install -d -m 0755 /etc/tentacle
sudo install -m 0640 -g tentacle dist/tentacle.example.toml /etc/tentacle/tentacle.toml   # then edit it
sudo -u tentacle tentacle check-config --config /etc/tentacle/tentacle.toml
```

Stop if `sha256sum -c` does not say `OK`. Enable the unit as the rollout ticket
for the device says (the unit's own header lists its groups).
