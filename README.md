# FlynnOS

FlynnOS is one app that ties together the tech bits of a whole life: tickets,
notes, lists, a calendar, a knowledge base, and connectors to the things around
the house. It runs on a small always-on box at home (called ARCADE), works
without the internet, costs nothing per month, and is built AI-first: AI agents
write most of the code and the owner mostly reads, ticks things off and asks
questions. Everything the app knows is kept in one append-only, hash-chained
log, and every fact carries a label saying where it came from (outside source,
AI guess, research, document, or confirmed by the owner).

This repository is the OS itself. It is a normal Rust workspace with normal CI.

**Where it runs and what is built.** FlynnOS's ledger service runs on ARCADE (F-029); the Mac app (PORTAL) and Claude's app reach it over SSH, with keys only, and remote MCP at `mcp.plotnode.io` is built but not yet turned on (`docs/design/remote-mcp.md`). Its ticket system, kept in the ledger, is called **Sea of Possibilities** ("Sea", F-037); all tickets go there, GitHub stays the code tracker. **The F-019 renames have not landed:** the service and binary are still `flynnosd` (the design name is GRID, `gridd`), `flynnos-junk` is DEREZ, and SENTRY and FLYNN KEY are not built; see `docs/design/names/README.md` for what is built and what is not. Decisions are in `docs/decisions.md`.

## Crates

| Crate | What it is |
|---|---|
| [`disc`](crates/disc) | The ledger: record format, hash chain, batches with a seal, append (in place with exact rollback, or pure), indexes by seq, hash, kind and stream, replay, a `Store` trait. Zero dependencies, no unsafe code, `no_std` with `alloc`. The clock and the hash function are injected. |
| [`disc-sha256`](crates/disc-sha256) | The SHA-256 that DISC ships with (FIPS 180-4). No dependencies, no `std`. |
| [`disc-store-file`](crates/disc-store-file) | Storage behind the `Store` trait: an in-memory store and an append-only segment file with torn-tail recovery and a configurable fsync policy (every batch, batched, manual). `std` only. Also holds the `soak` example used by background testing. |
| [`disc-bench`](crates/disc-bench) | Criterion benchmarks for DISC, dev only (keeps criterion out of `disc`). Run by `.github/workflows/bench.yml` on a schedule, never blocking. |
| [`privacy-hash`](tools/privacy-hash) | Not an OS crate: the private-data check. `privacy-hash` (on the owner's Mac) turns his list into salted hashes; `privacy-scan` (nightly) finds matches in the repository and its GitHub text without printing them. See [Private-data check](#private-data-check). |
| [`gem-check`](tools/gem-check) | Not an OS crate: the GEM page check (`docs/gem/README.md`). `gem-check pr` runs on every pull request (every registered thing has a page with the current `spec_hash`); `gem-check audit` runs nightly. |
| [`portal-drift`](tools/portal-drift) | Not an OS crate: the Portal drift checks (FT-277). Reads the Views registry data, the web page and the design tokens and says where they disagree (schema, layouts, columns, tokens, theme blocks when themes exist, renderers and overrides once the renderer manifest exists). Runs as a test in the `test` job of `ci`. |
| [`skill-check`](tools/skill-check) | Not an OS crate: validates every skill folder (a folder with a `SKILL.md`; the runbooks in `docs/runbooks` are skills) against the Agent Skills format, the `flynnos-catalogue` line and a secrets tripwire. Runs in `ci` as the `skill-check` job. |
| [`small-model-canary`](tools/small-model-canary) | Not an OS crate: the small-model canary (FT-194). Builds a pack of the MCP tool descriptions and a synthetic sample brief, asks a small model ten fixed questions and scores the answers with deterministic checks. Run by `.github/workflows/small-model-canary.yml` on a schedule and on dispatch, never blocking; findings go to an issue labelled `nightly`. |
| [`flynnos-blobs`](crates/flynnos-blobs) | The attachment store: content-addressed write-once blobs (sharded, atomic, deduplicated), separate attachment records, refcount plus grace-period GC, size limits, and bounded previews: image thumbnails (EXIF stripped, GPS reported apart), archive listing for zip, tar and tar.gz (list only, never extract). PDF text is deferred to a sandboxed helper. Dependencies: `image` (jpeg, png, webp, gif only) and `flate2` (pure-Rust backend). |
| [`flynnos-preview`](crates/flynnos-preview) | Previews. The jailed worker `flynnos-preview` (WP-8b): one blob on fd 0, a seccomp allow list, landlock where the kernel has it, rlimits, fail closed, Linux only. The preview service `flynnos-previewd` (#223): runs the workers as its own systemd `DynamicUser` with no network, reached on `/run/flynnos-preview/preview.sock` (the blob is passed as a descriptor). `flynnos_preview::client` (`PreviewClient`, `Previews`): the one API ingest (flynnosd) and the viewer call; it re-checks every answer, and the caller keeps the cache. Image thumbnails, zip/tar listings, PDF page count, first-page thumbnail and text through pdfium. Without the default `worker` feature the crate is the client only. It is also the shared viewer's renderer (F-024 phase 1, `viewer`, for now a thin adapter over `Worker`): a PDF page or an image at a width, a PDF's text page by page, HTML as sanitised, inert Markdown (all in the jail), plain text and Markdown checked as UTF-8 and cleaned; cached by (hash, page, width, deriver version). MCP reads it through `get @view/sha256:<hex>` and `resources/read flynn://view/...`; an edit is `upload` plus the plan op `revise`. |
| [`flynnos-items`](crates/flynnos-items) | The generic item store: id, kind, fields checked by a pluggable `Schema`, links, version token, claims, comments and change history, over DISC append and a TRAIL projection (the planner and `ItemReader`/`ItemWriter` are here; only TRON holds a writer). Plugins register kinds, ops and rule packs; the shared field types, numbering and the merge-safe conflict rule live here. No MCP, no plan ids. `serde` and `serde_json` only. |
| [`flynnos-links`](crates/flynnos-links) | The typed link graph (WP-2): each link is its own record `LK-n`, reference namespaces, the rules table per link type, a derived backlink index that is never written, and the pure batch checks (cycles, cardinality, dangling). No I/O, no store. |
| [`flynnos-tickets`](crates/flynnos-tickets) | The tickets plugin (WP-4), the content of Sea: eleven ticket kinds (`FT-n`) with statuses and groups, base and per-kind fields, two-level categories, tags with `similar_tag`, computed fields (group, lane, ready, overdue, due soon, urgency), CLU rules `TK-n`, and the ticket ops (`ask`/`answer`, close, move, bulk). Registers with TRON; writes only through it. |
| [`flynnos-mcp`](crates/flynnos-mcp) | The MCP server (MCP 2026-07-28, rmcp): a few general tools (`brief`, `find`, `get`, `plan`, `apply`, plus `comment`, `claim`, `release`, `history`, `upload`; F-023), registry reads (`get @...`, including the shared viewer's `@view/sha256:<hex>`), `resources/read` for blob links and viewer page pictures (`flynn://view/...`), the stdio transport Claude's app and PORTAL use through a forced-command ssh key, the hub socket to the ledger service, and the remote OAuth router (built, switched off). Never writes itself: every write is a call into TRON. |
| [`flynnos-sextant`](crates/flynnos-sextant) | Orientation, Stage 2 (pure logic, no MCP, no async): sessions and the read log kept in small append-only day files (`<data>/sextant/YYYY-MM-DD.jsonl`, replayed at start, pruned by retention), retractions computed from what a session was shown, the freshness gate decision (`off`, `warn`, `enforce`), the drift footer, and the signed anchor card (Ed25519 through `ring` behind the default `sign` feature; the seed type never prints). Time and randomness are injected. `flynnosd` opens the store, prunes it daily and writes `<data>/sextant/card.json`; `flynnosd sextant keygen` makes the card key in the secrets store. Dependencies: `flynnos-items`, `serde_json`, `ring`. |
| [`flynnos-channel`](crates/flynnos-channel) | A Claude Code channel (research preview, FT-210), separate from the MCP server: an MCP stdio server that pushes one-line notices (CI red on main and recovered, a retraction that needs an answer) into a running session as `notifications/claude/channel`. Read-only: its door refuses every tool but `brief`, `find`, `get` and `history`; outside text is cleaned before it is shown; nothing is acknowledged, so the next `brief` recovers a lost notice. "Job done" waits for `start_job` (FT-200). Dependencies: `flynnos-copy` (the door client), `serde_json`. |
| [`flynnos-junk`](crates/flynnos-junk) | A generator of malformed and adversarial ledger exports and segment files, for fuzz seeds and the Smoke Runner bots. std only. |
| [`trail`](crates/trail) | The event log read through upcasters (old payload versions are upgraded on read), plus a projection fold and a "rebuild from empty equals incremental" check. |
| [`flynnos-platform`](crates/flynnos-platform) | Everything that differs between macOS and Linux, in one small crate: data/config/log directories per OS (with overrides), launchd and systemd service install/uninstall/status, the single-instance lock on the data dir, clean shutdown on signals. Dependencies: `signal-hook` and `jiff` (the home time zone, `HomeZone`, with the tz database bundled). |
| [`flynnosd`](crates/flynnosd) | The service binary: TOML config, opens the DISC file store in the data dir and starts the kernel (TRON) over it, serves MCP to local clients on the ledger's Unix socket (`disc.seg.mcp/sock`, 0600 in a 0700 dir, same-user peers only; every stdio `flynnos-mcp --data <data dir>/disc.seg` is a client of it), health endpoint (plus RECOGNIZER's read-only `GET /system`), structured logs, the orientation store and signed card (`[sextant]`, `flynnosd sextant keygen`), and `install`, `uninstall`, `run`, `status`, `export`, `import`. Dependencies: `toml` (config parser), `flynnos-platform` and `recognizer`. |
| [`flynnos-portal-api`](crates/flynnos-portal-api) | The Portal's door into `flynnosd` (Stage 1, `[portal] listen`, off by default, loopback only): the `/api/v1` JSON router (`health`, `build` with the client "update ready" check, one POST command envelope over `plan`/`apply`, and `upload`, one file of at most 25 MB from a signed-in person), the `/events` SSE stream of `changed(kind, id, seq)` notices (ledger-seq event ids, replay or `resync` on reconnect, heartbeat comment) and its own accept loop with limits. Sign-in (Stage 2): a valid `__Host-session` cookie is the only way past the gate (agent tokens are refused), the `/api/v1/auth` routes sign in, enrol with an owner-minted link, re-check, add and revoke passkeys and sign out, `/events` is capped per session, and a command is stamped `flynn` from the session alone; every other route answers 401 (RL-57). Dependencies: `axum`, `hyper`, `tokio`, `tokio-stream`, `serde`, `serde_json` (all already in the tree), `flynnos-auth` and `flynnos-webauthn` (workspace crates). |
| [`recognizer`](crates/recognizer) | RECOGNIZER, the system monitor (M-1): the System panel's data (CPU, memory, disk, SoC temperature, Raspberry Pi power flags now and since boot, uptime, OS, network links, failed systemd units, clock sync) as a pure snapshot model with history rings for sparklines and a staggered polling schedule on an injected clock. Collectors behind a `Source` trait: Linux/ARM (`/proc`, `/sys`, statvfs, and `vcgencmd`, `systemctl`, `timedatectl` through an injectable runner), a macOS subset (`sysctl`, `vm_stat`), and `FakeSource`, the virtual ARCADE twin for tests and CI. Interface and unit names are redacted before they are stored (`enx<MAC>` becomes `eth (usb)`, mount/device/swap units keep only their type, template instances only the template). Served read-only from a published snapshot by GRID (the `flynnosd` service; the `gridd` rename has not landed) at `GET /system`, loopback only, and over MCP as the registry read `get {"ids":["@system"]}` (F-023: no new tool). Dependencies: `serde_json` and `libc` (statvfs). |
| [`eero-reader`](crates/eero-reader) | Read-only eero mesh reader (F-050.4): polls eero's unofficial cloud API and publishes every eero node, the network and the clients to Home Assistant over MQTT discovery, plus a retained `flynnos/network/topology` JSON graph. A systemd service on ARCADE (the session token never leaves it); `eero-reader login` stores the token in a 0600 file. API notes in `docs/design/eero-api.md`. Also packaged as the `addons/eero-reader` Home Assistant add-on. Dependencies: `rumqttc`, `serde_json`, `toml`, `ureq` + `rustls` (ring provider, webpki-roots; no openssl). |
| [`flynnos-assets`](crates/flynnos-assets) | The assets plugin (WP-5): assets (`AS-n`), places (`PL-n`), meters, append-only readings (`RD-n`) with corrections, location from manual and radio readings, imports that arrive unconfirmed and are assessed and confirmed. Registers with TRON (kinds, ops, CLU rules `AS-n`); reached through the existing `find`/`get`/`plan`/`apply`. std plus `serde_json`. |
| [`flynnos-codex`](crates/flynnos-codex) | The Codex v1 (`CDX-n`, shown as CODEX): articles with marked claims, files as versioned attachments, every text version with diff and rollback, search, tags with a starter list, possibly related, pinned articles in `brief`. Registers with TRON (kind, ops, CLU rule `CDX-001`); read through `get @codex...`. std plus `serde_json`. |
| [`flynnos-projects`](crates/flynnos-projects) | The projects plugin (GH #50, #237): projects (`PJ-n`), stages (`ST-n`, the boxes of the roadmap flow chart) and steps (`SP-n`), the `needs` and `tracks` links, a stage's shown status (`waiting` worked out from its dependencies), progress weighted by step effort (a step is done when the ticket it tracks is closed), the `@roadmap` read, CLU rules `PJ-n`. Registers with TRON; reached through the existing `find`/`get`/`plan`/`apply`. std plus `serde_json`. |
| [`flynnos-records`](crates/flynnos-records) | The record types (Stage 3 WP-A): the closed list of fifteen types and the new kinds inside them: decisions (`F-n`, padded `F-058`) and legacy decisions (`D-n`), status updates (`SU-n`), marks (`MK-n`, Flynn's highlights and notes on GEM pages, FT-715), notes (`NT-n`, Flynn's or an agent's, linked to any item; an agent never edits Flynn's words, FT-860), rules (`RL-n`) and instructions (`IN-n`), procedures (`PRC-n`, Stage 4: a skill's files as blobs, the manifest digest as its content hash, live only on the owner's confirm, served by `get @skill/<name>`), checkpoints and handoffs (`CP-n`), open loops (`OL-n`), people, services and devices. Flat payloads and closed lists the server checks. Registers with TRON. std plus `serde_json`. |
| [`flynnos-mirror`](crates/flynnos-mirror) | Stage 3 WP-M: pure parsers, renderers and the "formatting only" normaliser for the design repo's markdown (decision logs in both series, the instruction files, the rules draft, the pending lists, owner words), the manifest of paths the nightly copy owns, and the C1/C2 exit checks. No network, no git; file reads only through `read_tree` on a given directory. std plus `serde_json`. |
| [`flynnos-copy`](crates/flynnos-copy) | Stage 3 WP-E: the one-time importer of the design repo into FlynnOS records (`flynnos-copy import`, idempotent by import key and hash, numbered batches through the normal write path, a dry-run report). Talks to FlynnOS only through the MCP door. std plus `serde_json`. |
| [`flynnos-resolver`](crates/flynnos-resolver) | Portal stage 1 (FT-242): the offline resolver. A tiny DNS server on ARCADE that answers only the Portal's own host names (A, AAAA when set) so the Portal opens at home with the internet down; everything else is REFUSED, nothing is forwarded; 512-byte packet cap, per-source rate limit. Std only (the `service` feature adds the TOML config). Own binary and unit, see `deploy/resolver/README.md`. |
| [`flynnos-supervisor`](crates/flynnos-supervisor) | The worker supervisor, phase 1 (FT-198): the job state machine (`queued`, `claimed`, `running`, `reporting`, `verified`, `failed`, `waiting_owner`, `abandoned`) as pure functions over an event list, so a replay gives the same state; heartbeat leases with expiry and retry rules; the evidence checker (the lie detector: the claimed PR exists, CI ran and passed, the diff is not empty, the ticket links the PR, the author never merges) over observed facts; and the record each transition would write. No runner, no process spawning, no ledger writes yet. std only. |
| [`flynnos-recur`](crates/flynnos-recur) | The recurrence engine for tickets: a series with calendar, since-done and meter triggers (whichever first), missed styles (stay overdue, catch up, skip), warning window, end conditions, and "this instance" versus "from now on" edits. Pure logic, injected clock, no I/O. One dependency (`jiff`, bundled tz database); `serde` is an optional feature. |
| [`lightcycle`](crates/lightcycle) | LIGHTCYCLE, the live activity feed (M-3): structured events for every MCP tool call (started, finished, failed, plan ready, apply result) with turn ids and tool groups, a bounded in-memory ring with in-process subscriptions, and pure views for the UI (a turn's timeline for the Flight recorder, per-group counts and afterglow for the Switchboard). Events carry ids, names, counts and timings only, never values. std only. |
| [`flynnos-tron`](crates/flynnos-tron) | TRON, the kernel's single writer: it owns the item store's only `ItemWriter` and every write goes through it (caps and plugin ops, plan, apply, one atomic DISC batch). Principals carry a role and a channel (owner only through a verified owner proof, never over MCP); plugins register kinds, ops and the roles that may call them; `core::decide` is the decision under the writer lock as a pure function. Hosts the FlynnOS side of the shared write-safety engine (`mws-engine` from S.A.W., pinned git dependency: `Domain`, atomic `Journal`, `HoldStore`, `PrincipalSource`) and, until that engine ships `plan` and `invoke_safe`, the interim plan/apply. A test fails the build if anything outside the kernel can write. |
| [`iotower`](crates/iotower) | I/O TOWER, the unified log feed (M-2): one in-process bus in GRID (the `flynnosd` service; the `gridd` rename has not landed) that every source writes to (`arcade.*`, `kernel`, `systemd.*`, `usb`, `flynnos`, `mcp`, `tron`, `plugin.<id>`). Level floor (info by default), identical repeats folded into one entry shown as xN, a per-source token bucket whose drops show as one "N lines dropped" entry, errors pinned until acked, a bounded ring, secrets masked on arrival, and a persistence hook for warn and up (no store writes here). The core is pure with an injected clock. Adapters behind features: `journald` (`journalctl -f -o json` through an injectable runner) and `usb` (a diff of `/sys/bus/usb/devices`). MCP reads it through the existing tools (F-023): `find {view:"logs", filter:{source, level, since}}` is the tail and `get {ids:["@logs"]}` the summary. |
| [`flynnos-ui-core`](crates/flynnos-ui-core) | The UI core (docs/design/ui.md §2): event → update → view-model in the Elm/Crux shape, pure Rust, `std` only, no I/O. One actions registry (id, title, default keys, GEM page) drives the keymap, which-key, the ⌘K / `:` palette, the status-bar key hints and help; `f` link hints, the focus model and the panels/layout tree are computed here; theme roles (Field Kit by default, APCA-checked), text-size steps, and the `Lens` trait for UI plugins. |
| [`flynnos-ui-tui`](crates/flynnos-ui-tui) | The screens, written once with ratatui (`ratatui-core` + `ratatui-widgets`, no terminal backend): draws a view-model into a ratatui buffer. Every shell uses it; tests render to `TestBackend` and compare snapshots, no GPU needed. |
| [`portal`](crates/portal) | PORTAL, the Mac shell: a native GPU window (winit + wgpu, our own cell renderer, swash glyphs) drawing the ratatui grid with IBM Plex Mono: the load screen, then the four-panel main view. Mac first; also builds on Linux. `portal --screenshot f.ppm` renders one frame off-screen. |
| [`portal-live`](crates/portal-live) | PORTAL's live side (no window code): the connection to FlynnOS on ARCADE (MCP over an ssh transport, read-mostly, agent `portal`; see `docs/portal-live.md`), the polling worker and the lenses that fill the main-view panels. `fake-arcade` is a test stand-in for ARCADE. |
| [`clu`](crates/clu) | CLU, the kernel's rules layer: rules as data (stable id, revision, refusal code, GEM page, watch, check), judged on the state before and after a batch. A batch is refused only if it creates a new violation (old breakage never blocks); Shadow rules warn; an owner's SENTRY right (cancel, comment) is judged in report mode. Includes the kernel rule KR-001 (changing a field the owner set needs a reason; no field is protected). TRON runs it at plan time and again under the writer lock. Property tests: seeded check = full check, determinism, packs only tighten. |
| [`ecoflow-reader`](crates/ecoflow-reader) | EcoFlow DELTA Pro (with extra batteries) over its local Wi-Fi TCP port 8055: every field it pushes and every control it accepts, to MQTT with Home Assistant discovery; Home Assistant add-on `addons/ecoflow-reader`. Writes off unless `allow_writes`; each write is range-checked and confirmed from the unit's next report. Protocol table: `docs/design/ecoflow-wifi.md`. Dependencies: `rumqttc` (plain TCP), `serde_json`. |
| [`flynnos-auth`](crates/flynnos-auth) | Remote MCP authorization (docs/design/remote-mcp.md): the scope registry, the client allowlist and redirect matching, opaque tokens stored as SHA-256 hashes, PKCE S256, the owner PIN as an Argon2id hash, the grant store (`auth/` with a stable lock file and read-modify-write) and the OAuth state machine (consent, PIN lock, codes, rotating refresh with grace, revocation, the access check), and Portal sign-in (`portal_session`: passkey store, `__Host-session` sessions, enrol and recovery links, route guards, security-page data). No HTTP. Dependencies: `serde_json`, `argon2`, `serde`, `flynnos-webauthn`. |
| [`flynnos-webauthn`](crates/flynnos-webauthn) | A small WebAuthn relying-party verifier for the Portal: one relying party, ES256 and EdDSA, `none` or self attestation, server-held single-use challenges, replay fixtures, fuzz targets. No HTTP, no storage. Dependencies: `ring` (C and assembly inside, same as rustls; reason in its Cargo.toml), `serde`, `serde_json`. |
| [`flynnos-config`](crates/flynnos-config) | The one environment file, `flynnos.toml` (F-017), and the `flynnos` command: `check`, `show`, `apply` (preview with NEEDS-YES / RESTART / RELOAD marks, then atomic writes of the generated `flynnosd.toml` and `portal.toml`), numbered generations with `rollback`, `--try` with a detached auto-revert and `keep`, and `migrate` from today's files. Per-machine overrides (`[machine.NAME]`), secrets by name only, every generated file checked against the real type that reads it. Phase 1: generations live on disk; TRON recording, `authorized_keys` and the Claude desktop JSON are phase 2. Dependencies: `toml`, plus `flynnosd` and `portal-live` for the real-type checks. |
| [`flynnos-ha-export`](crates/flynnos-ha-export) | The Home Assistant status publisher (off by default, `[ha_export]` in `flynnosd.toml`, `[service.ha_export]` in `flynnos.toml`). One HA device, **ARCADE FlynnOS**, made by MQTT discovery, publishing what only FlynnOS knows: version and uptime, systemd state of `flynnosd`, `flynnos-preview`, `vaultwarden`, `caddy` and `glances-api` (a text and a problem flag each, every 30 s), Sea counts (open, waiting on Flynn, active, unanswered questions; numbers only), the last success and result of `sea-backup` and `vaultwarden-backup` with a "stale" problem past 26 h, apt upgrades, reboot required and the last FlynnOS update. It does not repeat Glances' CPU, temperature, disk, memory or network. An availability topic with a last will, retained configs, plain MQTT (LAN, no TLS) with the password read from a 0600 file owned by the service user. Read-only: it publishes and never subscribes. The Up list (F-046) is published too: per target its health state (`down`, `key_failed`, `stale`, `updating`, `unknown`, `up`, `off`) and last seen, with entities added and removed as targets come and go. Live CI (FT-184, `[ci_mqtt]`, off by default, same plain-MQTT and password-file rules, its own login and topics under `flynnos/ci`): per repository PERISCOPE has measured, one HA device with the queue depth (queued and in-progress runs), the running jobs (name, workflow, runner label, never the runner's name), each workflow's colour on main and when it was last observed, read from PERISCOPE's saved `state.json`. Only measured values, all retained; the availability topic says `offline` when that data is stale or unreadable. No machine metrics are invented for hosted runners. Freshness is per repository (a stale or failed repository goes unavailable alone) and running jobs are unknown, not 0, when PERISCOPE did not read them. Repository, workflow and job names and runner labels reach the broker retained, readable by whoever may read those topics. Dependencies: `rumqttc` (no TLS), `serde_json`, `toml`, `recognizer` (the command runner), `flynnos-devices` (the health state words), `libc` (the password file's owner). |
| [`flynnos-ha`](crates/flynnos-ha) | Home Assistant for the `home_assistant` MCP tool: its own MCP tools, any WebSocket command and any REST request, over the home network. The key is a file on the service's machine, read at each call. Dependencies: `tungstenite`, `serde_json`. |
| [`flynnos-ha-read`](crates/flynnos-ha-read) | The Home Assistant read path for the Portal Home tiles (F-073; off by default, `[ha_read]` in `flynnosd.toml`, `[service.ha_read]` in `flynnos.toml`). One WebSocket from flynnosd to Home Assistant, subscribed only to an allowlist of entity ids written per tile in the config (nothing listed means nothing connects and nothing shows). Read-only by construction: the only messages sent are `auth`, `subscribe_entities` and `ping`; anything else Home Assistant sends is dropped. Latest value only, with a unit and the time it changed, served as outside data at `GET /api/v1/tiles`; when Home Assistant is down or silent the tiles say stale and how long ago, and a tile with no value says unknown, never a number. The token is read from a 0600 file named in the config (`token_file`) and never logged. Plain `ws://` on the LAN (no TLS stack). Dependencies: `tungstenite` (sync WebSocket client, `handshake` feature only, no TLS; the WebSocket framing and handshake are not worth hand-rolling), `serde_json`, `toml`, `libc` (the token file's owner). |
| [`flynnos-notify`](crates/flynnos-notify) | Notifications, both ways with smart routing (F-063.5, FT-311). Pure, no I/O; `serde` and `serde_json` only. The two message kinds (something needs you, something is down), a registry of signed-in devices by kind (desktop browser, iPhone, iPhone browser), the routing plan (Web Push for browsers; the HA Companion app for the iPhone through FlynnOS's HA alert event and one HA automation; the iPhone browser only as a fallback), the generic message text (a count, never a name) and the HA automation YAML. The notify service name is `[notify] ha_service` in config. Not built yet: the Web Push sender and the Portal's device registration. |
| [`flynnos-devices`](crates/flynnos-devices) | The device hub (docs/design/devices.md): the registry of devices from `[[device]]` sections of `flynnos.toml` (checked against real types; credentials are named, never written), the plugin trait (doors, typed ops with versions and argument schemas, risk classes R0 to R3, shell and EG4, and the `devices:read`, `devices:write` and `devices:shell` scope each needs), the op router that checks door, class, scope and arguments before any preview or run, saves a snapshot before every write and rate-limits R2 ops, device text marked untrusted, and a fake device for tests. `get @devices` and `get @device/<id>` read it. Per-device holds with fences that never repeat (lifted from the ledger at start). TRON runs `device` ops in `plan`/`apply`: scopes judged per op type at plan and again at apply, an intent and an outcome record per op in DISC (record kind 31, the `DA-n` records), stop at the first failure. The secrets store (`<data>/secrets/`, 0700, never exported or backed up; `flynnosd secrets ...`), the masker (every secret value, live and recently rotated, plus key, token and JWT shapes, is removed from everything the hub returns and from what DISC records), the SSH CA signer (system `ssh-keygen`; 15-minute certs, `-O clear`, `source-address`, forced command per principal; `flynnosd ca ...`) and the `linux-host` plugin (typed ops over system `ssh` with ControlPersist no longer than the cert; the on-device runner is `scripts/flynnos-run`; `service.restart` takes `*.service` units only, and the sudoers lines it needs are in the script header; without a CA the plugin is off with a warning and the box still starts; sockets live in `[ssh].run_dir`, default `/run/flynnos`, a `RuntimeDirectory` of the unit), and the `arcade` plugin (FT-190: narrow tools for the box itself on a `local` door, beside the shell: `arcade.logs.tail`, `arcade.service.status`, `arcade.deploy.status` and `arcade.backup.now`; units from an allowlist in `[device.arcade]`, fixed argv to `/usr/bin/journalctl` and `/usr/bin/systemctl`, no shell). No shell tool, Home Assistant plugin or approvals yet. Dependencies: `serde_json`, `toml`, `disc-sha256`; runs the system `ssh` and `ssh-keygen`. |
| [`kora-core`](crates/kora-core) | Kora's shared brain library (FT-791, epic FT-771): the pure logic a Tentacle (device probe), Kora (the brain on ARCADE) and the Proving Ground share. Versioned JSON wire types (event, heartbeat, would-have plan, signed order with canonical `signed_payload()`, incident, and the batch a Tentacle posts with its caps and shape check, one type for both sides), the secret scrubber (token shapes, high-entropy strings, stable IP placeholders, home paths, e-mail; safe on huge, invalid-UTF-8 and escape-laden lines), the Drain template miner with stable template ids, detectors (rate per hour of day, rarity, silence, trend to threshold, CUSUM), TOML playbooks with a fixed action allowlist, the update policy, maintenance flows, the planner (warn-mode plans, cooldowns, max tries; log text never picks an action), incident grouping over a dependency map, and the embedded starter pack of 43 playbooks. No I/O, no clock, no unsafe code; `serde`, `serde_json`, `toml` and `regex` only. |
| [`tentacle`](crates/tentacle) | The Tentacle (FT-792, epic FT-771): Kora's probe on each Linux device, run as its own unprivileged user under a hardened systemd unit (`dist/tentacle.service`: `Type=notify`, watchdog, `MemoryHigh=112M`, `MemoryMax=128M`, no swap, `CPUQuota=25%`, `ProtectSystem=strict`). Collectors, each switchable with its own budget: the journal (`journalctl -o json`, cursor saved), `/dev/kmsg`, udev (netlink), systemd failed units and restart loops (`systemctl` polling), Docker events (hand-written HTTP over the unix socket; off by default, since the docker group is root-equivalent: use a read-only socket proxy), `smartctl -j`, /proc and /sys metrics, package simulations (apt, dnf, pacman), gateway, DNS and clock checks, and optional Jellyfin, Gluetun and qBittorrent checks (API keys read from files the config names). Pipeline: normalise, scrub per source, strip the unit prefix, Drain, dedup with counts, local detectors, the kora-core planner in **warn mode**, then an on-disk spool with a size cap that keeps critical items up to a hard ceiling of four times the cap. Pushes ed25519-signed batches to Kora's `POST /kora/v1/ingest` over HTTPS (ureq, rustls on ring; `Kora-Key` and `Kora-Signature` headers, a `batch_id` kept across retries and restarts; a 413 halves the batch and drops a lone oversized item with a self-event and backoff; heartbeats are kept when a batch fails) with backoff and a heartbeat every minute. `--out FILE` is the Proving Ground hook. Runs no fixes; orders reach `tentacle-act` (over its socket, never sudo, at most two at once) only when `act = "enabled"` and the playbook is enforce, both off. Linux only (builds everywhere). Dependencies: `kora-core`, `serde`, `serde_json`, `toml`, `ring`, `ureq`, `rustls`, `libc`, `signal-hook`. |
| [`tentacle-act`](crates/tentacle-act) | The Tentacle's small root helper (FT-792): started per connection by `tentacle-act.socket` (socket activation, no sudo, no arguments, a fixed config path whose files must be root's alone, every directory on their real path checked; serves only root and the Tentacle's user by `SO_PEERCRED`, gives the order 10 s to arrive and the run 25 minutes), reads one signed Kora order on stdin, checks the ed25519 signature against Kora's pinned key, the device, expiry, lifetime, clock skew and a single-use nonce (under an exclusive lock held through the run; lock and store root's with mode 0600), then checks every step against a compiled-in allowlist with per-verb argument rules (unit names by pattern and on a configured list, never `sshd*`, `tentacle*` or `systemd-*`; mount points under a configured list, containers on a configured list) and refuses an order whose worst case runs past 20 minutes, before running any; runs fixed argv (no shell) and answers JSON. Refuses everything unless its config says `act = "enabled"`; nothing calls it in this round. Dependencies: `kora-core`, `serde`, `serde_json`, `toml`, `ring` (verify only), `regex`, `libc`. |
| [`kora`](crates/kora) | Kora on ARCADE (FT-793): Tentacle enrolment (a key waits until `sudo flynnosd owner kora accept`), the signed ingest listener (`POST /kora/v1/ingest`, loopback behind Caddy; caps, per-device rate limits, idempotent batch ids), an append-only JSONL event store apart from the ledger (raw events pruned after 30 days; incidents, would-haves and marks kept), incidents per device and across devices, silence alerts, the warn-mode planner with evidence, one ticket per incident fingerprint, the Portal views and the warn-mode scorecard, the Proving Ground lab pull and replay, and an unused signed-order path. Warn mode only: it never acts on a device. |

The Portal web app is in [`web/`](web) (Svelte 5 SPA, its own CI in `web.yml`, dependency budget in `web/DEPENDENCIES.md`). It is built in `arcade-build.yml` into the same signed tarball under `web/`, and `scripts/arcade-update.sh` installs it to a versioned folder under `/srv/flynnos-portal/` and flips a `current` link, rolling it back with the binaries. Caddy's template and the notes on building it are in [`deploy/caddy/`](deploy/caddy).

The DISC crates (`disc*`, `trail`) use only the Rust standard library. Other code in this
repository (the test scripts in `arcade/`) is shell because it only drives
Docker and QEMU.

## Running flynnosd

```sh
cargo build --release -p flynnosd
flynnosd install        # macOS: launchd user agent. Linux: hardened systemd unit (sudo)
flynnosd status         # service manager state plus the health endpoint
```

The data dir is the only thing that matters: moving from the Mac to ARCADE is
`flynnosd export f.flynnosx` (service stopped), copy the file, `sudo flynnosd import
f.flynnosx` on ARCADE (as root, so it fills `/var/lib/flynnos`; a plain-user
import is refused while the system service is installed), then `sudo flynnosd
install`. The archive carries
a checksum per file and one for the whole stream, and import verifies it, then
replays the DISC hash chain, before it reports success. `flynnosd help` lists
the flags and the directories used on each OS. Tagged releases (`v*`) attach
binaries for macOS arm64/x86_64 and Linux arm64/x86_64 with `SHA256SUMS` and a
build provenance attestation (`gh attestation verify <file> --repo
PlotNode-Field-Robotics/flynnos`).

Every push to `main` also builds the ARCADE binaries (`flynnosd`, `flynnos-mcp`, the preview
worker `flynnos-preview` and service `flynnos-previewd`, linux arm64, glibc 2.36 floor, plus the
pinned libpdfium, sha256- and ELF-checked) on a free arm64 runner and publishes them to the rolling prerelease
`arcade-latest`. On ARCADE, `scripts/arcade-update.sh` installs them, restarts
`flynnosd`, and rolls back if the daemon does not come up on the new binary. It
checks the build attestation (signed by `arcade-build.yml` on `main`) and refuses to
install without it, so ARCADE needs `gh` (`sudo apt install gh` on Raspberry Pi OS
trixie). `gh attestation verify` needs a GitHub token even for this public repo: run
`gh auth login` once, or export `GH_TOKEN` (no scopes needed). To have ARCADE install each new
build by itself (a 1-minute timer, attestation still required, health checked through Caddy,
rollback and a failed-build list), see [`deploy/arcade-update/`](deploy/arcade-update). Open `flynnos-mcp`
sessions keep the old binary until they restart. libpdfium goes to
`/usr/local/lib/flynnos/libpdfium.so` (0644, root). The first time, `sudo flynnosd install`
adds the preview units (it refuses a libpdfium that is not the pinned build or not 0644
root-owned); `scripts/arcade-preview-smoke.sh --unit` then checks a PDF preview and the jail
probe through the real unit.

### Time zone

Times shown to people use one home zone (decision F-013), set with `time_zone` in
the flynnosd config (an IANA name, default `America/Phoenix`: UTC-7 all year, no
daylight saving). Stored instants stay UTC, so changing it never rewrites
history. `flynnosd status` and `flynnosd paths` show it; human-readable (`text`)
log lines use it, and JSON log lines keep the UTC `ts` and add an `offset`
field. `flynnos-mcp` takes `--time-zone` or `FLYNNOS_TIME_ZONE` (same default),
and its `brief` shows `home_zone`, `now_local` and `today`, with a `t_local`
beside each `t`. Someone else running FlynnOS changes this one setting.

ARCADE setup: also set the machine's own clock zone to match, so the shell and
other tools agree with FlynnOS:

```sh
sudo timedatectl set-timezone America/Phoenix
```

## Build and test

The toolchain is pinned in `rust-toolchain.toml` (rustup installs it on first use).

```sh
cargo build --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

CI (`.github/workflows/ci.yml`) runs these checks. One job, `checks`, runs the
small ones in sequence (each its own named step, all reported even when one
fails): `cargo fmt --all --check`, `cargo deny check` (licenses, advisories,
sources), `skill-check`, the optional-feature builds and tests of
`flynnos-recur` and `flynnos-periscope` (`recur-serde`), the Chrome extension
checks, and the MCP conformance suite for both spec revisions. `clippy`
(`cargo clippy --workspace --all-targets --locked -- -D warnings`) is its own job
on Linux x86_64 (the `cargo build` line above is not a separate CI job). `cargo
test --workspace --locked` runs on Linux x86_64 on every pull request and in
the merge queue, and on Linux aarch64 and macOS arm64 on pushes to main and by
hand (`workflow_dispatch`). A push to main is a commit the merge queue already
tested, so it skips the x86_64 tests, clippy, `checks` and the web jobs and runs
`warm-cache` instead, which keeps the x86_64 Rust cache warm for pull requests.
A pull request that changes only documentation text (`docs/` outside
`docs/gem/`, `skills/`, top-level `*.md`) skips the test legs (`rust-changes`);
the web jobs run only when `web/` or the Caddy template changed. The single
required check `ci` treats those skips as passes. A red macOS test on main opens or updates an issue labelled
`nightly`. ARCADE is aarch64 Debian and the development machines are arm64
Macs, so both are covered.

The add-on image builds (`addon-images.yml`) build only the apps a pull request
touches (see `addons/README.md`), and `arcade-build.yml` (the shipping build and
its browser suite) runs on pushes to main, not on web-only pull requests.

Background testing that never blocks a pull request:

- `virtual-arcade` (nightly): the workspace tests, a soak and a `kill -9`
  recovery drill inside Debian arm64 containers capped at 2 GB like the real box,
  and a QEMU arm64 boot smoke. See `.github/workflows/virtual-arcade.yml`.
- `nightly`: mutation testing with cargo-mutants and the Kani proof harnesses
  in `crates/disc/kani/`. See `.github/workflows/nightly.yml`.
- `privacy`: looks for the owner's private data in every branch, every commit
  message and all pull request and issue text. Nothing public says whether
  anything matched; the places go to a private issue, never the text.
  See [Private-data check](#private-data-check).

- `fuzz`: cargo-fuzz targets for DISC decoding, replay and the file store's
  torn-tail recovery. See [Fuzzing](#fuzzing).

A failing background job opens or updates an issue labelled `nightly`.

## Private-data check

The owner's private data (names, addresses, numbers, anything on his list) must
never be on GitHub in plain text, in any branch, commit, pull request or issue.
The list stays on his Mac. This repository only ever sees salted hashes of it.

**The tools** (`tools/privacy-hash`, std only plus the repository's own SHA-256):

- `privacy-hash` runs on the Mac. It reads the list (one entry per line), picks
  a random salt and prints one line, the value for the GitHub secret
  `PRIVACY_HASHES`. It never prints or writes the entries; warnings name line
  numbers only.
- `privacy-scan` runs in the nightly `privacy` workflow. It reads the secret from the
  environment, walks every ref's commit messages, file names and file contents
  (all history, text files up to 5 MiB) and the text of pull requests, issues,
  comments and review bodies, and prints nothing about what matched.

**How matching works.** Text and entries are split into words (letters and
digits), lowercased, and compared as `SHA-256(salt, words joined by a space)`.
Punctuation and spacing do not matter: `(555) 123-4567` also finds `555.123.4567`.
An entry of three words is hashed as a three-word phrase and matches only those
words together; a one-word entry matches that word anywhere, so entries under 4
characters warn when you hash them. Unicode is lowercased with std; NFKC is not
applied (it would need a dependency). A GitHub secret holds 48 KB, about 750 entries.

**What the check cannot find.** It is a safety net, not a guarantee.

- Spelling it does not normalise: camelCase or run-together words (`JohnSmith`),
  digits without the separators you listed (`5551234567` vs `555-123-4567`; list
  each form you care about as its own line), zero-width characters and homoglyphs,
  other encodings (base64, URL-encoding, hex), and hyphenation across a line.
- Files it cannot read as text: binaries, PDF, zip, images and their EXIF data,
  UTF-16 files, anything over 5 MiB (all skipped and counted in the report).
- Places it does not look: branch and tag names, tag messages, author and
  committer names and emails, paths that contain a newline.
- GitHub text it does not fetch: commit comments, releases, the wiki, discussions,
  edit history of issues and comments, comments that were deleted, and commits
  that were force-pushed away (unless a pull request head still holds them).

**Where results go.** This repository is public, so anything public that depends
on what matched leaks something. Nothing public does: no issue, no comment, no
count, no artifact, no job output and no step summary. The places (file and line,
commit, pull request or issue number; never the text; file names are escaped,
including bidi and zero-width characters, and a name that itself matches is
withheld) go to one open issue in the private repo
`PlotNode-Field-Robotics/everything-app`, titled `privacy check: N places (run <id>)`.
Each run edits that issue (title and body) instead of opening another. Set the
repository variable `PRIVACY_REPORT_MODE` to `none` to turn the private report off.

The whole check is one job, `scan`, in the Environment `privacy`, and its last step
files the issue on every run (it does nothing when nothing matched), so the public
shape of a run does not change with the result. `PRIVACY_HASHES` is in the
environment of the scan step only, and `PRIVACY_REPORT_TOKEN` in the environment of
the filing step only. The report goes from the scanner to that step as a file on
the runner, not as a job output (step and job env values are printed in the log
header of a step, and job outputs reach later jobs), and the step's output is
discarded. The report is cut at 60,000 bytes (GitHub stops at 65,536 characters)
with a note saying how many places were left out.

`PRIVACY_REPORT_TOKEN` is a fine-grained personal access token with resource owner
`PlotNode-Field-Robotics`, repository access to `everything-app` only, and the single
permission Issues: read and write (nothing else). Both secrets live in the
Environment `privacy` (main only).

**What still leaks.** One bit, at most: if the private repository or the token is
unusable the filing step fails (a red run), but that happens whether or not
anything matched, because the token and the issue list are checked first. Run
timing can differ a little between a clean run and one that files an issue. Nothing
public says whether anything matched. It never blocks a pull request, and the
workflow never closes the issue; removing data from history is the owner's call.

**Turn it on.** The secrets live in the GitHub Environment `privacy`. Keep the list outside the
repository, for example `~/private-list.txt`. Run this from a clone of this
repository, on a commit you have reviewed (a tagged release or `main` after review:
the tool reads your list, so do not run unreviewed code on it):

```sh
set -o pipefail
blob=$(cargo run --release -q -p privacy-hash -- ~/private-list.txt) \
  && [ -n "$blob" ] \
  && printf '%s' "$blob" | gh secret set PRIVACY_HASHES --env privacy --repo PlotNode-Field-Robotics/flynnos
unset blob
```

The blob is captured first, so a failed hash never sets an empty or partial
secret, and it is never printed. Run it again whenever the list changes (a new
salt each time; the secret is replaced). Without the secret the workflow prints a
notice and ends green. To test, run the workflow from the Actions tab (`privacy`,
"Run workflow").

## Fuzzing

The cargo-fuzz targets live in `fuzz/`, a separate Cargo workspace on a pinned
nightly compiler (its own `rust-toolchain.toml`), so the normal build, CI and
`cargo deny` never see it.

| Target | What it checks |
|---|---|
| `header_decode` | `Header::decode` and `Record::decode` on raw bytes and on headers built field by field: nothing panics, and whatever decodes encodes back to the same bytes. |
| `decode_replay` | `decode_all`, then `replay` and `verify_chain`: they agree with each other and with the records. Seeded from `flynnos-junk`. |
| `verify_chain` | Structure-aware: histories built with the real `append` always verify and round-trip; a tampered record, a dropped, swapped or duplicated record never verifies. |
| `store_torn_tail` | `FileStore::open` on raw segment bytes and on real store files that were cut and bit-flipped: `Refuse` leaves the file alone, `TruncateTornTail` leaves a file that opens cleanly with the same records, and a pure cut keeps exactly the whole batches before it. |

Run one locally (needs `cargo install cargo-fuzz`; rustup fetches the pinned nightly):

```sh
cd fuzz
cargo fuzz run verify_chain -- -max_total_time=60
```

`.github/workflows/fuzz.yml` runs every target nightly and on dispatch (the
`seconds` input sets the time cap per target, default 600) on free runners. The
corpus is kept in the Actions cache between runs. A crash uploads its input as the
artifact `fuzz-crash-<target>`, fails that job, and opens or updates the issue
"nightly: fuzz crash" (label `nightly`; only the `report` job has `issues: write`).
It is never a required check. To reproduce: download the artifact, then
`cd fuzz && cargo fuzz run <target> <crash-file>`.

### Junk data for the Smoke Runner bots

`flynnos-junk` writes files that are wrong in one named way. Every kind starts
from a valid history built with the real kernel, so the damage is the only
problem; the same arguments always write the same bytes.

```sh
cargo run -q -p flynnos-junk -- list                       # every kind
cargo run -q -p flynnos-junk -- ledger all --count 5 --out /tmp/junk   # ledger exports (.disc)
cargo run -q -p flynnos-junk -- store any --count 50 --seed 7 --out /tmp/junk   # segment files (.seg)
cargo run -q -p flynnos-junk -- store torn-mid-body --out /tmp/junk
```

- `ledger` files are what `disc::decode_all` reads. Feed them to anything that
  imports an export, then `verify_chain`.
- `store` files are what `FileStore::open` opens; open each with both
  `Recovery::Refuse` and `Recovery::TruncateTornTail`.
- `KIND` is a name from `list`, `all` (every kind, `--count` files each) or `any`
  (`--count` files of random kinds). Files are named
  `<target>-<kind>-<seed>-<n>.<ext>` and each path is printed.
- A bot should treat a panic, a hang, an out-of-memory kill, a refusal reported as
  success, or a file that opens and then fails to read as a finding, and report
  it as an issue with the file's name, so the same bytes can be written again.

## Stages

Each stage is done when the owner can actually do the thing, not when a gate says so.

| Stage | Name | Done when |
|---|---|---|
| 0 | Clean slate | This repository: the OS crates with their history, normal CI, a PR merges on green with nobody pressing anything. |
| 1 | Tickets and MCP | Claude plans, tracks and closes its next batch of work only in FlynnOS tickets, through FlynnOS's MCP tools. Runs on a Mac first. |
| 2 | Home on ARCADE and the human view | A ticket can be added from a phone and an AI sees it over MCP. |
| 3 | Knowledge base and backups | Three real questions about the owner's own things get right, labelled answers. |
| 4 | Notes and lists, the first plugins | A note written on the phone becomes a ticket, with a list hanging off it. |
| 5 | Calendar, projects and the help viewer | A week runs from FlynnOS's calendar. |
| 6 | Connectors, read-only first | Battery and solar state can be checked through FlynnOS instead of the vendor apps. |
| 7 | Credentials and acting on the world | An API token is rotated through the credential broker without the AI ever seeing it. |
| 8 | Field link and cars | A reading from a far corner of the property shows up on the phone. |
| 9 | Grow | Self-improving plugins, sandboxed outside plugins, and more testing bots, all optional and never blocking. |

## Contributing

See [CLAUDE.md](CLAUDE.md) for how work is done here (it applies to people and agents alike).
