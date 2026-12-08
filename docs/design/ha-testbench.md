# Home Assistant testbench (F-053.2)

Status: built, runs on GitHub (`.github/workflows/ha-testbench.yml`). The owner
approved it: a job that runs the real Home Assistant Core and Mosquitto with fake
devices, and every FlynnOS Home Assistant app must pass it before it is
installed on the HA Yellow.

## What it proves

A real Home Assistant Core (`2026.12.0`, the owner's version, pinned by image
digest) and a real Mosquitto (`2.0.23`, password login, pinned by digest) run on a
free `ubuntu-24.04` runner. The real binaries of the readers, built from the
branch, talk to fake devices, and the checker (`tb`) asks Home Assistant what it
ended up with.

| piece | how |
|---|---|
| EG4 | `fake-eg4` makes two pseudo-terminals and serves Modbus RTU slave 1 (9600 8N1 framing, function 03/04/06/16) with a synthetic register map (live 200..234, flags 100/101 and 108/109, serial 186..197, settings 300..337 and 406..426). The real `eg4-reader` opens the pty like a serial port. |
| eero | `fake-eero` is a small HTTP server with synthetic account, network (three nodes) and devices (six entries, one with a bad MAC, one offline). `eero-reader` is built with its test-only `testbench` feature and `EERO_TESTBENCH_ALLOW_HTTP=1`, so it can use `http://127.0.0.1:18080`; without both it still refuses anything but `https://`. |
| Home Assistant | onboarded through the API (below), MQTT integration added through its config flow, entities read through the REST API and templates (device registry). |
| Dashboards | when `dashboards/flynnos.json` and `addons/flynnos-dashboards/flynnos-cards.js` exist on the branch, the cards are installed the way the app does (`/config/www/flynnos`, theme), registered as a Lovelace resource and saved as the `flynnos` dashboard through the frontend's own websocket, and every view is opened in headless Chrome at 1440 and 390 px. Without those files the step prints a notice and passes. |

### Assertions (each one is a row in the job summary)

- bootstrap: Home Assistant answers; onboarding gives an owner token; version is 2026.12.x; the MQTT integration reaches `loaded`.
- EG4, writes off: 20 sensors across two inverters read the right value, unit and device class (battery, PV, output, load, temperature, mains); `state_class` is measurement; working mode, warning ("Mains zero crossing lost"), fault ("None"), fault flag (problem), up flag (connectivity); device registry says EG4 Electronics, 3000EHV-48, "EG4 1", and two inverters are two devices; settings are read-only sensors (equalization time 30 min); no number, select, switch or button exists; a write command on the command topic never reaches the inverter (no write frame, value unchanged); only 03/04 frames were ever sent.
- EG4, writes on: equalization time is a number (min 5, max 900, step 5, unit min); the sensor twin is gone; the remote switch (420) is not a switch without `allow_power_control`; `number.set_value` 600 arrives as one FC06 frame on register 335; the reader reads 335 back afterwards; Home Assistant shows 600; an off-grid value (7) and a power-off command are refused with no write frame; the value stays 600.
- eero: WAN, mesh, client count, speed test (910 and 38.4 Mbit/s, data_rate), per node status, backhaul, mesh bars, clients and firmware; node devices sit under the network device (`via_device`); five device_trackers with the right home/not_home and `source_type: router`, the bad MAC is skipped; topology sensor (4 clients, 3 nodes) and the retained `flynnos/network/topology` topic (3 nodes, 4 clients, a gateway-to-internet edge, 2 inferred node edges); node serials appear nowhere; the fake saw only authenticated GETs of the three read paths; reader status is `ok`.
- dashboards (when present): the frontend connects, resource and dashboard save, per view and size: flynnos cards rendered, no `hui-error-card`; no console or page errors anywhere.

The list in the job summary is the source of truth; this is its shape.

## Bootstrap approach

First-run onboarding through the REST API: `POST /api/onboarding/users` creates
the owner (random per-run password), the auth code is exchanged at
`/auth/token`, the three remaining onboarding steps are posted, then the MQTT
config flow is driven with REST. The tokens are an access token (30 minutes) and
a refresh token, written to `ha-auth.json` (mode 0600) and refreshed on 401 by
the checker. A long-lived token was the first idea, but Home Assistant only
creates those over its websocket; the refresh token does the same job here with
plain HTTP. The browser step logs in by putting the same tokens in
`localStorage`. A pre-seeded `.storage` was rejected: its format is internal and
changes between releases.

The Mosquitto password, the owner password and the fake eero session token are
random per run and masked in the log.

## What it cannot prove

- **The Supervisor install step.** Add-on config validation (`config.yaml`
  schema), the build of the add-on image on the HA Yellow, `bashio` and the
  `services: mqtt` credential hand-over (`run.sh`) are not exercised: the readers
  get their MQTT login from the environment, as `run.sh` would pass it. Static
  checks of the add-on files and the image build belong to `app-images`.
- **Real serial hardware.** The pty has no baud timing, no RS-232 levels, no
  USB adapter, no real inverter timing or its quirks. The EG4 register map here is
  synthetic; its match to a real unit was checked on the bench (see
  `crates/eg4-reader`).
- **BLE** and anything Bluetooth.
- **The real eero cloud**: login, code, refresh, TLS to `api-user.e2ro.com`,
  rate limits, field changes. The fake serves the shapes in `docs/design/eero-api.md`.
- **aarch64.** The job runs amd64; the HA Yellow is aarch64 (the CI test matrix
  covers the Rust code there).
- **A running Home Assistant over days**: restarts, database size, upgrades.
- The owner's real dashboards, entities and areas: the testbench has only the
  fake entities, so cards for other devices show their "unavailable" state.

## Adding a reader

1. A fake under `tools/ha-testbench/src/bin/` (Rust), with synthetic data and a
   request log.
2. A phase in `tb.rs` with assertions (value, unit, device class, device registry).
3. A step in the workflow after the eero step, and the reader on the `cargo build`
   line. EcoFlow: see `ci/ha-testbench/ecoflow/README.md`.
4. The reader's add-on must pass before it is installed on the HA Yellow.

A test-only escape hatch in a reader (like eero's `testbench` feature) must be a
Cargo feature that is off by default, needs an environment variable as well, and
has a unit test showing it is closed by default.

## Making it a required check

Not done here (branch protection is the owner's call). The workflow's job is
`ha-testbench`. It only runs when the paths in its `on:` block change, so a
required check needs either the `paths:` filters removed (the check then always
reports), or the job moved into `ci.yml` and added to the `ci` job's `needs`.
Then add the check in the repository's branch rules.

## Notes

- Python is used once, `ci/ha-testbench/dashboards.py`: Playwright has no Rust
  client. It uses the runner's Chrome; only the Python client is installed
  (`playwright==1.63.0`, the version the dashboards workflow uses).
- Dependencies of `tools/ha-testbench`: `libc` (pty), `serde_json`, `ureq`
  without TLS (Home Assistant on localhost), `rumqttc` without TLS (reads the
  retained topology topic). All already in the workspace. Test tooling only.
- GEM: this adds no registered FlynnOS thing (no MCP tool, plan op, CLI
  command or config key of `flynnosd`), so no GEM page is owed.
