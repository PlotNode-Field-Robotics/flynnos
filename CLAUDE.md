# CLAUDE.md: how work is done in this repo

FlynnOS is a normal Rust workspace with normal CI. Read `README.md` first for
what it is, the crates and the stage table.

## Rules that survive from before

1. **Commits are under the owner's name, in UTC.** Author and committer are
   `Joshua Bryan <45343084+rafe-walker@users.noreply.github.com>`, run git with
   `TZ=UTC` so both dates end in `+0000`. Every commit message ends with the
   attribution lines the session gives you (the `Co-Authored-By` line and the
   `Claude-Session` line).
2. **No private data on GitHub.** No real names (other than the commit identity
   above), addresses, serial numbers, IP addresses, account ids, keys or tokens
   in any file, commit message, issue or PR. Tests use synthetic data only. Real
   data lives on the owner's own box and backups. Secret scanning and push
   protection are on for this public repo.
3. **Free GitHub Actions only.** No paid runners, no paid services.
4. **Rust first.** The ledger crates (`disc*`, `trail`) are pure Rust and use only `std`. The core crates (`flynnos-items` and the new ones that build on it: links, tickets, assets, projects) are pure Rust and use `std` plus `serde` and `serde_json`, nothing else; any other dependency needs a reason and passes `cargo deny`. The service crates (`flynnos-platform`, `flynnosd`) prefer pure Rust and use a few vetted dependencies (no openssl; a dependency with some C or assembly inside, such as `ring` under rustls, is allowed with a written reason, F-051.4); every new dependency needs a reason and passes `cargo deny`. Shell is fine only
   where it just drives other tools (Docker, QEMU, CI glue).
5. **Keep the GitHub Project current** (org project "FlynnOS"): it shows what is
   being worked on now, and every PR is linked to it.
6. **Use free Actions, containers and the Smoke Runner bots** for non-blocking
   testing: github.com/rafe-walker/gguf-runner-smoke runs small free models that
   test things, build simple helper tools, parse logs and throw junk data at our
   tools to try to break them. Their findings arrive as issues or PR comments.
   They never block a merge.

## Build and test

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Tests run on GitHub (Linux x86_64, Linux aarch64, macOS arm64). Locally,
`cargo build`, `cargo fmt --check` and `cargo clippy` are enough. Commit
`Cargo.lock` changes; CI uses `--locked`.

## PR flow

branch -> PR -> CI green -> one independent review -> merge.

- Work on a branch; never push to `main`.
- Open a PR linked to the Project. The one required check is `ci` (an aggregate
  of fmt, clippy, tests on three platforms and cargo-deny).
- One independent review (a different agent or person than the author), then merge.
- Background jobs (`virtual-arcade`, `nightly`) are never required checks. When
  one finds something it opens or updates an issue labelled `nightly`; triage
  those issues like any other work.

## Workflows

- Pin every action by full commit sha with the version as a comment. Dependabot
  keeps them current.
- Minimal permissions: `contents: read` by default, `persist-credentials: false`
  on checkout, `issues: write` only on the job that files an issue.

## Design notes

Design decisions and the owner's own words are kept in a separate private
repository. This repository holds the code, its tests and its CI.
