# FlynnOS Tentacle

The Tentacle is Kora's probe. This app runs it inside Home Assistant, so Home
Assistant reports to Kora like the other FlynnOS devices. It runs in **warn mode
only**: it reads, scrubs and reports. It never changes anything.

## What it can do

- **Read the host journal**, read-only: HA Core, the Supervisor, every app
  container and the kernel (`journald: true`).
- **Read the Supervisor's info** with this app's own token and the lowest role
  (`hassio_role: default`). It calls exactly seven fixed paths, all `GET`, on
  `http://supervisor`: `/info`, `/host/info`, `/os/info`, `/core/info`,
  `/supervisor/info`, `/resolution/info` and `/backups/info`. From them it
  reports versions and available updates, installed apps and their state, the
  Supervisor's issues and "unhealthy" or "unsupported" flags, disk use, and the
  date of the newest backup.
- **Read `/proc` and `/sys`** for memory, load, pressure and temperatures, and the
  `/data` disk's free space.
- **Send signed batches to Kora** at `kora_url` over HTTPS. Events are scrubbed on
  the device before they leave it.

## What it cannot do

- It cannot stop, start, update, install or remove apps, Core, the Supervisor or
  the OS. The `default` role does not allow it, and the code has no such call.
- It cannot call Home Assistant services or read entities: it has no Home
  Assistant API access (`homeassistant_api` is off). The TV watcher will add a
  narrow, fixed-path read later, in its own change.
- No host network, no privileged mode, no full access, no Docker socket, no
  devices, no open ports, and no access to your config, media, share or SSL
  folders. It only writes to its own `/data`.
- It never acts on what it finds: `act` is disabled and there is no act path in
  this app.
- The Supervisor token stays in the app's environment. It is sent only to
  `http://supervisor`, never to Kora, and never written to disk or the log.

## Options

```yaml
device_id: DV-0                                  # this device's FlynnOS id
kora_url: https://kora.example.test:8443         # Kora's base URL, https only
kora_public_key: 0000...0000                     # Kora's ed25519 public key, 64 hex
kora_ca_cert: ""                                 # optional: Kora's CA certificate (PEM)
quiet_ssh_sources: []                            # optional: peer addresses to ignore
```

- `device_id`, `kora_url` and `kora_public_key` have no default: the app will not
  start until they are set.
- `kora_public_key` and `kora_ca_cert` are **public values, not secrets**. Leave
  `kora_ca_cert` empty when Kora's certificate is from a public CA.
- `quiet_ssh_sources` is a list of peer addresses (digits, hex, `.`, `:`, `*`)
  whose SSH "Connection closed/reset by ADDR port N [preauth]" lines are
  dropped: a health check that connects and leaves. It reads the SSH app's own
  lines (`app_core_ssh`, and `addon_core_ssh` on an older Supervisor), which Home
  Assistant logs at error priority. Empty (the default) drops nothing. Lines that
  name a user, any other text, and real warnings and errors are always kept.
- The app also leaves out its own startup and status lines, the Supervisor's
  routine `INFO` lines (including the app's own polls of its info endpoints), the
  battery monitor's per-sample `INFO` lines and Mosquitto's routine lines, so
  they do not become incidents. Warnings, errors and failures are always kept.
- On start the app writes `/data/tentacle.toml` from these options and the
  shipped HA profile (`crates/tentacle/dist/ha-app/tentacle.ha-app.toml`), checks
  it, and stops with a clear log line if anything is wrong.

## Accepting its key

On first start the app makes its own device key in `/data/tentacle/device.key`
(mode 0600). Kora keeps a new key **waiting** and ignores its batches until
Flynn accepts it.

1. Open the app's **Log** tab. It prints the line
   `Device key fingerprint: <16 hex>` and the exact command to run.
2. On ARCADE, check that the fingerprint matches, then run
   `sudo flynnosd owner kora accept <device_id> <fingerprint>`.
3. Heartbeats and events show up for the device in the Portal, in warn mode.

## Backups

The key is left out of Home Assistant backups (`backup_exclude`). After a
restore the app makes a new key, which waits in Kora until it is accepted again.
The rest of `/data` (state and spool) is backed up as usual.

## Updates

The image is built on GitHub from this repository and pinned per version. To
update, bump `version` in `config.yaml`; Home Assistant then offers the update.
Nothing is compiled on the Home Assistant machine.
