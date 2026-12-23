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
| `batch` | The `Batch` a Tentacle posts to Kora's ingest (`kora-batch/1`), its caps (`MAX_BODY`, `MAX_EVENTS`, `MAX_HEARTBEATS`, `MAX_WOULD_HAVES`), the signing domain tag and `Batch::check()`, Kora's shape check. One type for the Tentacle and Kora (FT-815); signing and signature checks live in those crates. |
| `scrub` | The `Scrubber`: token shapes (GitHub, AWS, JWT, Slack, `sk-`), `Authorization` values (Bearer, Basic, Token), private key blocks (also across lines), secret key/value pairs matched on name parts (`accessToken=`, `DBPASSWORD=`, `--password x`, quoted values whole), URL credentials, long high-entropy strings (hex of 32+, hex and base64url of 20+ with enough entropy; UUIDs and `sha256:` digests kept), IPv4 (also zero-padded) and IPv6 addresses including embedded IPv4 (stable `<ip4:n>` placeholders per run; code like `std::fmt::Display` untouched), MAC addresses, home paths and e-mail addresses. Lines are capped, invalid UTF-8 is decoded lossily, escapes are stripped, and every pattern runs on the linear-time regex engine. |
| `drain` | The Drain template miner: fixed-depth parse tree, similarity threshold, masking of numbers, hex, UUIDs and paths. A template id is a hash of the template text, so it is stable across runs and devices. The state serialises and loads back. |
| `detect` | Rate per template per hour of the day, rarity (new or rare), silence (a template that stopped), a least-squares trend with time to threshold ("disk full in 3 days"), a two-sided CUSUM change point, and heartbeat silence. A `Finding` turns into an `Event` so playbooks match it. |
| `allow` | What may run, shared with `tentacle-act`: the verbs and checks the root helper runs, the units nobody touches (the helper also asks systemd for a unit's other names, `Alias=`, and refuses when it cannot tell) and what never runs on a PiKVM. A playbook whose fix the helper cannot run is record only (`count_returns = true`: Kora still counts its returns and asks for a person). |
| `playbook` | TOML playbooks (design v2 section 4): match on source, a message glob, words (every entry present, alternatives split by `|`, case-insensitive, at word starts, with `not_words` to exclude: FT-1167, FT-1168), unit, container, fields, device role, severity and burst count; confirm checks, urgency, incident grouping, explanation, pause, remedy, expected result, cooldown, max tries, escalation and mode (`observe`, `warn`, `enforce`, `ask`). Verbs come from the fixed `ACTION_VERBS` allowlist and checks from `CHECKS`. |
| `policy` | The per-device update policy (design v2 section 6): the window with its time zone, `idle_when` (PSI limits, no Jellyfin playback for a while), the security deadline, reboot mode, containers and `abort_if`. `decide()` says go, wait, abort or escalate. |
| `maintenance` | Ordered flows, such as the NUC's graceful media maintenance run: quiesce in order, update, reboot if needed, then bring back in dependency order with a verify after each stage. Services that were off before the run stay off. |
| `planner` | Events plus state in, `WouldHave` plans out. It never runs anything, keeps cooldowns and try counts per key, escalates when the tries run out, and marks every plan with its playbook's mode. |
| `incident` | The per-device dependency map (a drive feeds a mount, which feeds services) and the grouper that merges related events in a window into one incident with one cause. |
| `pack` | The starter pack: 66 playbooks (`playbooks/*.toml`) and the NUC media flow (`maintenance/nuc_media.toml`), embedded with `include_str!`. |

## Log text is data, never instructions

Every verb in a plan comes from a playbook's fixed lists (or the flow it
names), never from an event. An event field only ever fills an argument slot,
and only when the value passes `wire::safe_arg` (letters, digits and
`. _ / @ + = , -`, not starting with `-`, no `..`). Anything else becomes
`<blocked>` and the plan is marked blocked, so it can never become an order.
Tests feed prompt-injection text, shell metacharacters and planted secrets
through the whole pipeline to keep it that way.

## Notes for the Tentacle and executor builders

- **`safe_arg` is a shape check, not a policy.** It allows absolute paths
  and the characters `=`, `,`, `@` and `+`, so on its own it accepts
  `/etc/shadow`, `a=b,c=d` or `user@host`. The executor must validate every
  argument **per verb** before it runs anything: a mount path must sit under
  an allowlisted prefix (for example `/mnt/`), a unit name must match a unit
  pattern such as `^[A-Za-z0-9@_.:-]{1,128}\.(service|timer|mount)$`, a
  container name must be one the device's config names, and so on. Refuse
  anything else, even inside a validly signed order.
- **Strip unit prefixes before Drain.** Journal lines often start with
  `jellyfin[1234]: ` or `systemd[1]: `; feed Drain the message after that
  prefix (keep the unit and pid as event fields), or one service's lines
  split into a template per pid and every template looks new.
- **Scrub line by line, and name each writer.** The scrubber keeps state
  across calls: address placeholders, whether a private key block is open,
  and a secret split over lines. Call `Scrubber::scrub_stream` with the unit
  or container so each writer has its own state while address numbers stay
  shared (`scrub_field` for a value that is not a line), or use one
  `Scrubber` per stream.
- **What an open key block hides.** After a `-----BEGIN ... PRIVATE
  KEY-----` line, only key body lines are redacted: one token of base64, the
  `Proc-Type:` and `DEK-Info:` headers, a blank line. The writer that
  logged the marker may put text in front: behind as many words as the
  marker had, the line goes whole. On any other line of that writer, every
  run of base64 characters that could be key text (4 or more, not a plain
  word or a decimal number) is redacted, so ordinary lines stay readable
  but lose odd tokens (`ssh2`, hashes, paths). A run of 40 or more counts
  as key body for the block's end. Not caught there: a short run that reads
  as a word or a number. The block ends at the END line, after
  `scrub::MAX_PEM_GAP` other lines in a row, or after `scrub::MAX_PEM_LINES`
  lines. While any writer's block is open, a bare base64 line is redacted
  whoever writes it, unless it is one ordinary word; other one-token lines
  (`OK`, `Restart2`, a path of letters and `/`) are lost for that while. At most `scrub::MAX_STREAMS` writers with something
  open are remembered, and silent ones are dropped.
- **Redacted key lines are not silence.** Skip lines equal to
  `<private-key>` in rarity, silence and rate detectors; never count them as
  a template going quiet.
- **Planner state can fill up.** A new key is refused with
  `SuppressReason::StateFull` when `MAX_TRACKS` keys are live; surface it
  as a warning (something is flooding distinct keys).
- **Errors, not empty output.** `Order::signed_payload()` and
  `Drain::to_json()` return `Result`; on an error do not sign, verify or
  save.
- **Bounded state.** The planner remembers at most `planner::MAX_TRACKS`
  keys (only idle keys are forgotten, never live cooldowns or try counts)
  and the incident grouper at most `incident::MAX_OPEN` open incidents
  (the oldest by last time goes first). Every time
  difference on an event's `time_ms` saturates, so hostile times cannot
  overflow.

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
