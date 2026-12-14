# Code map

One page: what each part is and where to start. Go straight to the file named here and read only the part you need. Do not read `README.md` in full (it is long), and do not survey the whole repo first.

Whoever adds, moves or removes a big part updates this page in the same pull request. CI fails when a path in backticks here does not exist.

## How a request travels

- **Writes:** everything goes through one writer, `crates/flynnos-tron`, which plans and applies over the item store `crates/flynnos-items` and appends to the ledger `crates/disc`. Nothing else may write (`crates/flynnos-tron/tests/one_writer.rs`).
- **Agents:** a client runs `flynnos-mcp --data ...`, which joins the one running service inside `flynnosd`, or starts one when none runs (`crates/flynnos-mcp/src/hub.rs`).
- **Web:** browser, then Caddy (`deploy/caddy`), then `crates/flynnos-portal-api` (routes and rules), then `crates/flynnosd/src/portal.rs` and its `portal_*.rs` neighbours (the data). Web writes use one command route, `crates/flynnos-portal-api/src/commands.rs`.

## The big parts

| Part | Where | Start at |
|---|---|---|
| Service that runs on ARCADE | `crates/flynnosd` | `crates/flynnosd/src/daemon.rs`; config keys in `crates/flynnosd/src/config.rs` |
| Agent tools (MCP) | `crates/flynnos-mcp` | `crates/flynnos-mcp/src/tools.rs` (the list), `crates/flynnos-mcp/src/reads.rs`, `crates/flynnos-mcp/src/writes.rs`, `crates/flynnos-mcp/src/brief.rs` |
| Plan and apply | `crates/flynnos-tron`, `crates/flynnos-items` | `crates/flynnos-items/src/plan.rs` (very long: search, do not read through), `crates/flynnos-tron/src/interim.rs` |
| Rules that refuse a write | `crates/clu` (the engine), run by `crates/flynnos-tron/src/rules.rs` | the rules themselves: `crates/flynnos-tickets/src/rules.rs`, `crates/flynnos-records/src/rules.rs` |
| Tickets | `crates/flynnos-tickets` | `crates/flynnos-tickets/src/kinds.rs` |
| Other records | `crates/flynnos-records` (decisions, rules, status updates, marks), `crates/flynnos-codex`, `crates/flynnos-projects`, `crates/flynnos-assets`, `crates/flynnos-links`, `crates/flynnos-blobs` (files) | each crate's `lib.rs` |
| Sessions, brief, freshness | `crates/flynnos-sextant` | `crates/flynnos-mcp/src/gate.rs` is where it plugs in |
| Portal web app (Svelte 5) | `web/` | `web/src/App.svelte`, then the screen in `web/src/views` |
| Sign-in and approvals | `crates/flynnos-auth`, `crates/flynnos-webauthn` | `crates/flynnos-portal-api/src/gate.rs` |
| The `flynnos` command and `flynnos.toml` | `crates/flynnos-config` | `crates/flynnos-config/src/cli.rs` |
| GEM (the manual) | `docs/gem`, built in by `crates/flynnos-gem-pages` | `docs/gem/README.md`; the checker is `tools/gem-check` |
| GitHub status | `crates/flynnos-periscope` | `crates/flynnos-periscope/src/service.rs` |
| The screen behind a PiKVM (the `screen` tool) | `crates/flynnos-devices/src/screen.rs` | `crates/flynnos-devices/src/screen.py` is what runs on the PiKVM; the tool is `crates/flynnos-mcp/src/screen.rs` |
| Home Assistant, solar, network | `crates/flynnos-ha` (the `home_assistant` tool), `crates/flynnos-ha-read`, `crates/flynnos-ha-export`, `crates/eg4-reader`, `crates/ecoflow-reader`, `crates/eero-reader`, `addons/` | power equipment: never change a setting |
| Getting builds onto ARCADE | `.github/workflows/arcade-build.yml`, `scripts/arcade-update.sh`, `deploy/` | `deploy/arcade-update/README.md` |
| Claude plugin and skills | `plugins/flynnos-anchor`, `skills/` | |

Retired: the old terminal app (`crates/portal`, `crates/portal-live`, `crates/flynnos-ui-core`, `crates/flynnos-ui-tui`). The web Portal replaced it. Do not build on it.

## Common jobs

- **Change a Portal screen:** the view in `web/src/views`, its parts and logic in `web/src/lib`. Tickets list: `web/src/views/Views.svelte`, `web/src/lib/tickets.ts`. One ticket: `web/src/views/Item.svelte`. GEM: `web/src/views/Help.svelte`.
- **New Portal screen:** one file in `web/src/screens` (address, menu place, view), the view, its row in `tools/gem-check/src/surface.rs` (Flynn's yes first), and a page in `docs/gem/web-screen`.
- **New Portal data:** a source trait and route in `crates/flynnos-portal-api` (copy `crates/flynnos-portal-api/src/marks.rs`; mount it in `crates/flynnos-portal-api/src/routes.rs` and export it in `lib.rs`), its other half in `crates/flynnosd` (copy `crates/flynnosd/src/portal_marks.rs`; plug it in in `crates/flynnosd/src/portal.rs`), the types in `web/src/lib`, and the pretend server in `web/e2e/mockapi.ts`.
- **Change an agent tool:** `crates/flynnos-mcp/src/tools.rs` its page in `docs/gem/mcp-tool`, and the size list `crates/flynnos-mcp/tool-tokens.json` (the `estimate` command in `CLAUDE.md`).
- **New setting:** `crates/flynnosd/src/config.rs`, its line in `crates/flynnosd/src/gem.rs` (Flynn's yes first), `crates/flynnos-config/src/model.rs`, and its page under `docs/gem`.
- **Browser tests:** `web/e2e`, roughly one file per screen; shared helpers in `web/e2e/fixtures.ts`.

## Traps

- Tests run on GitHub, not here. In `web`, run `npm run check`, `npm run lint` and `npm run build`. Never commit `node_modules`, not even as a link: add files by name.
- Pull requests test Chrome only; Safari runs in the merge queue. For a web change run all of it first: `gh workflow run web.yml --ref <branch> -f full=true`.
- A changed tool, op, setting, command or screen needs its GEM page in the same pull request. `cargo run -p gem-check -- pr --base origin/main` says what is missing.
- The checker's own lists (the `gem.rs` files and `tools/gem-check`) change only with Flynn's yes, also when a job above names them.
- Golden files are refreshed by the `golden-bless` workflow, never by hand.
- The update script on ARCADE does not update itself when `scripts/arcade-update.sh` changes.
- `docs/design` is history as well as plan. Where it disagrees with the code, the code is right. Current decisions are in FlynnOS.
