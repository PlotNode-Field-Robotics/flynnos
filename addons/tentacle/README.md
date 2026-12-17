# FlynnOS Tentacle (Home Assistant app)

Runs the Tentacle (Kora's probe, [`crates/tentacle`](../../crates/tentacle)) with
`platform = "ha_app"`: it reads the host journal and seven fixed Supervisor info
endpoints with the lowest role, and reports to Kora in warn mode. It never
changes anything. What it can and cannot do, the options and how to accept its
key: [DOCS.md](DOCS.md) (also the app's Documentation tab in Home Assistant).

## Files

- `config.yaml`: the app. `hassio_api` with `hassio_role: default`, `journald`,
  `backup_exclude` for the key. Nothing else.
- `Dockerfile`: a static musl `tentacle` from `rust:alpine`, on the Debian HA base
  (for `journalctl`). Built from the repository root by `addon-images.yml`.
- `tentacle-config.sh`: writes `/data/tentacle.toml` from the options and the
  crate's `dist/ha-app/tentacle.ha-app.toml`, checking each value first. The
  image build runs it once on synthetic values, then `tentacle check-config`.
- `run.sh`: reads the options, writes the config, logs the key fingerprint and
  starts the Tentacle.

## Install

1. The repository is already added in Home Assistant (Settings, Add-ons, Add-on
   store, Repositories: `https://github.com/PlotNode-Field-Robotics/flynnos`).
2. Install **FlynnOS Tentacle**, set `device_id`, `kora_url` and
   `kora_public_key` (and `kora_ca_cert` if Kora uses its own CA), start it.
3. Accept the fingerprint from the log in Kora ([DOCS.md](DOCS.md)).

Supported architectures: aarch64 and amd64.

## Releasing

Bump `version` in `config.yaml` and merge to main. The `addon-images` workflow
pushes `ghcr.io/plotnode-field-robotics/{aarch64,amd64}-addon-tentacle:<version>`.
After the first publish, make the packages public once (see
[`../README.md`](../README.md)).
