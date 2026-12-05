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

## Crates

| Crate | What it is |
|---|---|
| [`disc`](crates/disc) | The ledger: record format, hash chain, batches with a seal, append (in place with exact rollback, or pure), indexes by seq, hash, kind and stream, replay, a `Store` trait. Zero dependencies, no unsafe code, `no_std` with `alloc`. The clock and the hash function are injected. |
| [`disc-sha256`](crates/disc-sha256) | The SHA-256 that DISC ships with (FIPS 180-4). No dependencies, no `std`. |
| [`disc-store-file`](crates/disc-store-file) | Storage behind the `Store` trait: an in-memory store and an append-only segment file with torn-tail recovery and a configurable fsync policy (every batch, batched, manual). `std` only. Also holds the `soak` example used by background testing. |
| [`disc-bench`](crates/disc-bench) | Criterion benchmarks for DISC, dev only (keeps criterion out of `disc`). Run by `.github/workflows/bench.yml` on a schedule, never blocking. |
| [`flynnos-junk`](crates/flynnos-junk) | A generator of malformed and adversarial ledger exports and segment files, for fuzz seeds and the Smoke Runner bots. std only. |
| [`trail`](crates/trail) | The event log read through upcasters (old payload versions are upgraded on read), plus a projection fold and a "rebuild from empty equals incremental" check. |
| [`flynnos-platform`](crates/flynnos-platform) | Everything that differs between macOS and Linux, in one small crate: data/config/log directories per OS (with overrides), launchd and systemd service install/uninstall/status, the single-instance lock on the data dir, clean shutdown on signals. One dependency (`signal-hook`). |
| [`flynnosd`](crates/flynnosd) | The service binary: TOML config, opens the DISC file store in the data dir, health endpoint, structured logs, and `install`, `uninstall`, `run`, `status`, `export`, `import`. Dependencies: `toml` (config parser) and `flynnos-platform`. |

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

## Build and test

The toolchain is pinned in `rust-toolchain.toml` (rustup installs it on first use).

```sh
cargo build --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

CI (`.github/workflows/ci.yml`) runs these checks: `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets --locked -- -D warnings` on Linux x86_64
(the `cargo build` line above is not a separate CI job), `cargo test --workspace
--locked` on Linux x86_64, Linux aarch64 and macOS arm64, and `cargo deny check`
(licenses, advisories, sources). ARCADE is aarch64 Debian and the development
machines are arm64 Macs, so both are covered.

Background testing that never blocks a pull request:

- `virtual-arcade` (nightly): the workspace tests, a soak and a `kill -9`
  recovery drill inside Debian arm64 containers capped at 2 GB like the real box,
  and a QEMU arm64 boot smoke. See `.github/workflows/virtual-arcade.yml`.
- `nightly`: mutation testing with cargo-mutants and the Kani proof harnesses
  in `crates/disc/kani/`. See `.github/workflows/nightly.yml`.

- `fuzz`: cargo-fuzz targets for DISC decoding, replay and the file store's
  torn-tail recovery. See [Fuzzing](#fuzzing).

A failing background job opens or updates an issue labelled `nightly`.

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
