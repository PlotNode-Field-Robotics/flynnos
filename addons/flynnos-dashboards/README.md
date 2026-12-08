# FlynnOS Dashboards (Home Assistant app)

Installs the FlynnOS Lovelace cards, fonts and the `flynnos-plotnode` theme into
the Home Assistant config folder, then exits. It never touches anything else.

| Installed file | What |
|---|---|
| `/config/www/flynnos/flynnos-cards.js` | the cards, served as `/local/flynnos/flynnos-cards.js` |
| `/config/www/flynnos/fonts/*.woff2` | Chakra Petch, IBM Plex Mono, IBM Plex Sans (SIL OFL 1.1, Latin subset) |
| `/config/themes/flynnos-plotnode.yaml` | the theme (select it under Profile, Theme) |
| `/config/www/flynnos/VERSION` | the installed version |

## Install

Settings, Apps (Add-ons), App store, three-dot menu, Repositories: add
`https://github.com/PlotNode-Field-Robotics/flynnos` (already there for EG4
Reader). Install **FlynnOS Dashboards** and start it once. Then add the
resource and the dashboard (see [`dashboards/README.md`](../../dashboards/README.md)).
It is a first-run and every-start copy step: with `startup: once` it runs when
Home Assistant starts and exits, so an update of the app (new version) re-copies
the files on the next start. Files are replaced only when their content changed.

## Why it exits instead of staying idle

There is nothing to serve: Home Assistant serves `/config/www` itself. A
container left idling would show "started" while doing nothing and cost memory.
`startup: once` is the Supervisor's own mode for this. Shell is fine for the
copy step (CLAUDE.md: shell only where it just drives other tools).

## Why the cards are JavaScript (RULES R4)

Home Assistant's frontend only loads JavaScript custom cards, so this is the one
place Rust cannot be used. It is vanilla web components in one file with no
dependencies and no build step, so the file reviewers read is the file that runs.
The harness in `test/` is Python (Playwright) because that is what drives
headless Chrome in CI.

## The cards

All are `custom:flynnos-<name>` and read only. Every entity id has a default that
matches this house, and every id can be set in the card config.

| Card | What |
|---|---|
| `power-flow` | PV to EG4 1 / EG4 2 to bank and load, with "other systems" nodes (`others:` list, dashed "not linked yet" without an entity; set `soc:` and `power:` to light one up). `load_name` (default Caravan) and `load_icon` name the load. Dot speed follows the square root of power; 0 W is a dashed still track; reduced motion is respected |
| `bank` | `variant: full` or `compact`: capacity-weighted SOC, stored kWh, power, full-at / lasts-until (from capacity, charge and bank current, "—" when it cannot be worked out), pack SOC spread. `floor_pct` (default 20) sets the floor for lasts-until |
| `pack`, `pack-grid`, `cell-map` | one pack tile (`pack: <4 hex>`), all discovered packs (`sensor.pack_<id>_pack_<id>_soc`), the per-cell heat map |
| `inverter`, `solar-today`, `history` | inverter list; PV kWh today integrated from PV power history (there is no energy sensor); battery power plus SOC history, or any lines |
| `gauge`, `vitals`, `status-tile`, `stat` | arc gauge; ARCADE vitals; Up / Degraded / Updating / Down tiles with a 24 h bar from history (`tiles:` for a grid); stat tiles |
| `header`, `buildings`, `energy`, `notices`, `weather`, `cameras`, `favorites` | Overview pieces. `notices` derives its list from real entities only |
| `network-map`, `device-table` | read the eero reader's topology sensor (`nodes`, `clients`, `edges`); until it runs, the map shows known infrastructure and says "eero reader not running yet" |
| `panel` | cut-corner frame around stock cards (`cards:`) |

Theme variables `--fo-cyan`, `--fo-amber`, `--fo-ember`, `--fo-danger`, `--fo-void`,
`--fo-panel` and the three `--fo-font-*` can be overridden by any HA theme.

## FlynnOS status export hooks

`flynnos_*` sensors from the MQTT status export are picked up when present
(services list on `vitals`, notices) and never required.

## Test

`test/harness.html` renders the dashboard JSON against synthetic state
(`test/fixtures.js`, no real data). `test/shoot.py` loads every view at 1440 px
and 390 px, fails on console errors and horizontal overflow, and saves
screenshots. CI runs it in `.github/workflows/ha-dashboards.yml` and uploads the
screenshots. Reference renders are in `docs/screens/ha-dashboards/`.

## Releasing

Bump `version` in `config.yaml` and `VERSION` in `flynnos-cards.js`, and the
`?v=` on the resource URL. Merge to main: the `addon-images` workflow builds the
image from that commit and pushes
`ghcr.io/plotnode-field-robotics/{aarch64,amd64}-addon-flynnos-dashboards:<version>`,
then Home Assistant offers the update (details in [`../README.md`](../README.md)).
A packaging-only change (the card file unchanged, as in 0.1.1, the first
prebuilt image) bumps only `version` in `config.yaml`; the cards keep their
`VERSION` and the resource keeps its `?v=`.
