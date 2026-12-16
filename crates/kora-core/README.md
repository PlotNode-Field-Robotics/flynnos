# kora-core

Kora's shared brain library (FT-791, epic FT-771).

**Kora** is the brain that runs on ARCADE inside FlynnOS. A **Tentacle** is
the small probe on each device. The **Proving Ground** breaks virtual machines
on purpose and scores Kora against the truth. All three use this crate, so its
types are a contract: every wire type carries a `v` (schema version) field and
a reader refuses a version it does not know.

Pure logic only: no I/O, no networking, no clock (time is passed in as unix
milliseconds), no unsafe code (`#![forbid(unsafe_code)]`).

## What is in it

| Module | What it does |
|---|---|
| `wire` | `Event`, `Heartbeat`, `WouldHave`, `Order` and `Incident`, as JSON. `Order::signed_payload()` gives the canonical bytes a signature covers (a domain tag, then the compact JSON of every field but the signature). The signature itself is opaque bytes: signing lives in the service crates. `Order::check()` is the device-side shape check (device, expiry, mode, allowlisted verbs, safe arguments). |
| `scrub` | The `Scrubber`: token shapes (GitHub, AWS, JWT, Slack, `sk-`), Bearer and Basic values, private key blocks, `password=` and `api_key` style pairs, URL credentials, long high-entropy strings, IPv4 and IPv6 addresses (stable `<ip4:n>` placeholders per run), MAC addresses, home paths and e-mail addresses. Lines are capped, invalid UTF-8 is decoded lossily, escapes are stripped, and every pattern runs on the linear-time regex engine. |
| `drain` | The Drain template miner: fixed-depth parse tree, similarity threshold, masking of numbers, hex, UUIDs and paths. A template id is a hash of the template text, so it is stable across runs and devices. The state serialises and loads back. |
| `detect` | Rate per template per hour of the day, rarity (new or rare), silence (a template that stopped), a least-squares trend with time to threshold ("disk full in 3 days"), a two-sided CUSUM change point, and heartbeat silence. A `Finding` turns into an `Event` so playbooks match it. |
| `playbook` | TOML playbooks (design v2 section 4): match on source, a message glob, unit, container, fields, device role, severity and burst count; confirm checks, urgency, incident grouping, explanation, pause, remedy, expected result, cooldown, max tries, escalation and mode (`observe`, `warn`, `enforce`, `ask`). Verbs come from the fixed `ACTION_VERBS` allowlist and checks from `CHECKS`. |
| `policy` | The per-device update policy (design v2 section 6): the window with its time zone, `idle_when` (PSI limits, no Jellyfin playback for a while), the security deadline, reboot mode, containers and `abort_if`. `decide()` says go, wait, abort or escalate. |
| `maintenance` | Ordered flows, such as the NUC's graceful media maintenance run: quiesce in order, update, reboot if needed, then bring back in dependency order with a verify after each stage. Services that were off before the run stay off. |
| `planner` | Events plus state in, `WouldHave` plans out. It never runs anything, keeps cooldowns and try counts per key, escalates when the tries run out, and marks every plan with its playbook's mode. |
| `incident` | The per-device dependency map (a drive feeds a mount, which feeds services) and the grouper that merges related events in a window into one incident with one cause. |
| `pack` | The starter pack: 43 playbooks (`playbooks/*.toml`) and the NUC media flow (`maintenance/nuc_media.toml`), embedded with `include_str!`. |

## Log text is data, never instructions

Every verb in a plan comes from a playbook's fixed lists (or the flow it
names), never from an event. An event field only ever fills an argument slot,
and only when the value passes `wire::safe_arg` (letters, digits and
`. _ / @ + = , -`, not starting with `-`, no `..`). Anything else becomes
`<blocked>` and the plan is marked blocked, so it can never become an order.
Tests feed prompt-injection text, shell metacharacters and planted secrets
through the whole pipeline to keep it that way.

## Dependencies and why

All are pure Rust, already in the workspace lock file, and pass `cargo deny`.

| Crate | Why |
|---|---|
| `serde` (derive) | (De)serialise the wire types, the Drain and planner state, and every TOML file. |
| `serde_json` | The wire format between a Tentacle, Kora and the Proving Ground, and the canonical bytes an order is signed over. |
| `toml` (parse only) | Playbooks, the update policy, maintenance flows and dependency maps are TOML, as in the design. |
| `regex` | The scrubber and the Drain masks. The engine never backtracks, so matching is linear in the input and a hostile line cannot stall a Tentacle. |

No tokio, no networking, no crypto crate.

## Tests

`tests/core.rs` (scrubber, Drain, detectors, wire types, incidents, update
policy, maintenance, durations, globs) and `tests/playbooks.rs` (one test per
starter playbook on a synthetic log line, the planner, playbook loading,
hostile input, and a property-style fuzz test with a hand-rolled xorshift
generator). All data is synthetic: documentation address ranges only
(192.0.2.0/24, 2001:db8::/32), and planted secrets are assembled from pieces
at run time so no secret-shaped string sits in the source.

## Adding a playbook

1. Write `playbooks/<id>.toml` with one `[playbook.<id>]` table, in `warn`
   (or `observe`) mode.
2. Add it to `PLAYBOOK_FILES` in `src/pack.rs` (a test checks the folder and
   the list match).
3. Add a `case!` with a synthetic log line in `tests/playbooks.rs` and its id
   to `CASES`.
