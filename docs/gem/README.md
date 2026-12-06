# GEM pages

GEM is FlynnOS's help system (design: `docs/design/ui.md` section 6). This folder holds the pages and `gem-check` (in `tools/gem-check`) keeps them true. This is the minimal first format; the generator, `gem://` MCP resources and pager of U-3 (#78) build on it.

**Rule (Flynn, 2026-12-06):** every new or changed FlynnOS thing ships with its GEM page in the same PR.

## What needs a page

`gem-check` reads the code's own registries, not the source text:

| folder | one page per | read from |
|---|---|---|
| `mcp-tool` | MCP tool | `flynnos_mcp::tools::catalog()` |
| `plan-op` | plan/apply op type | `flynnos_items::plan::OPS` (name and spec version), plugin `OpSpec`s |
| `registry` | `get @...` registry | `flynnos_mcp::core::REGISTRIES`, `flynnos_tickets::REGISTRIES` (name and spec version) |
| `item-kind`, `status`, `link-type` | item kind, each of its statuses, link type | `Schema::kinds()`, `flynnos_tickets::kinds::KINDS`, `Schema::link_types()` |
| `cli` | `flynnosd` command and flag, `flynnos-mcp` flag | `flynnosd::cli::{COMMANDS, FLAGS}`, `flynnos_mcp::cli::FLAGS` (each with its help text) |
| `ui-action`, `ui-screen`, `ui-lens` | UI action (with its keys), screen, lens | `flynnos_ui_core::Model` registry plus the installed lenses |
| `config-key` | config key | `flynnosd::config::KEYS`, `portal_live::config::{CONNECTOR_KEYS, TERMINAL_KEYS}` (each with type and default) |

A thing the code does not yet list anywhere (device plugins and their ops, `[ssh]`, `[[device]]`: design only in `docs/design/devices.md`) is not checked until its registry exists. When you add a registry-less thing, add it to a registry list with a unit test that keeps the list true to the parser, like the lists above.

## The page

`docs/gem/<folder>/<slug>.md`. The slug is the id with `@` and `[]` removed and anything outside `A-Za-z0-9._-` turned into `_`. `gem-check list` prints every thing and its path.

```
---
id: brief
kind: mcp-tool
summary: one line
spec_hash: 93400b9d86fdb84b
---
# brief
ELI5, examples, the why.
```

`spec_hash` is the first 16 hex digits of the SHA-256 of the thing's spec, written out explicitly (never a `Debug` dump). `text_unchanged: <reason>` is the optional one-time exception below. A page containing `TODO: write` is a stub.

## What the hash covers, and what it does not

| thing | spec |
|---|---|
| MCP tool | name, title, description, input schema, annotations |
| item kind | name, prefix, parents, every field (name, type, required, description) |
| status, link type | kind and status with group; name, acyclic, description |
| UI action, screen, lens | id, title, scope, keys, overrides, GEM id; a lens is the ids of everything it registers |
| CLI command, flag, config key | synopsis or value plus its help text or type and default, written next to the list |
| plan op (core), registry | name plus a hand-kept `spec_version` number |
| plan op (plugin) | name, kinds, roles |

Honest limits:
- A `spec_version` only changes when a person bumps it. Whoever changes an op's or registry's behaviour must bump the number (in `gem.rs` of its crate); nothing can tell if they forgot. The same holds for the help text beside a CLI flag or config key: it is the part that can drift unseen.
- Behaviour that is not in a spec at all (what an op does with its arguments, what a tool returns) is checked only through the description or `spec_version` a person keeps current.
- Reverse checks (code to list) are tests in each crate: usage text to `FLAGS`/`COMMANDS`, the template to config `KEYS`, `OPS` to the parser and its error text. They cannot see a parser arm nobody listed.
- Device plugins and their ops, `[ssh]` and `[[device]]` are design only (`docs/design/devices.md`): not checked until they have a registry.

## What CI does

- **Pull requests** (`gem-check pr`, a step of the `test` job, seconds):
  - **Every thing:** the page exists, parses, names that thing and carries the current `spec_hash`. Deleting or breaking a page fails.
  - **Things added or changed** against `origin/main` (no base page, or the base page's hash differs from the code's) also: the page text differs from the base page's (a new hash alone is not an update) and there is no `TODO: write`.
  - **No doc change needed?** `--stamp <kind/id> --text-unchanged "why"` writes `text_unchanged: why` into the page. `pr` accepts it once and prints it for the reviewer; the next stamp drops it, and a reason already on `main` excuses nothing.
  - A base that has this README but no pages, or a base page that does not parse, is an error, not a first run.
  - Failures say what is missing and the path to create.
- **Nightly** (`gem-check audit`, non-blocking, one issue "nightly: GEM audit"): everything, including orphan pages (pages whose thing no longer exists), stale pages and the total stub count. Existing stubs are debt: they do not block PRs, but nobody may add one.

## Your workflow

1. Add or change the thing. `cargo run -p gem-check -- list` shows the pages you owe.
2. `cargo run -p gem-check -- seed` writes stubs for new things.
3. Write the page (replace the `TODO: write` line).
4. `cargo run -p gem-check -- --stamp <kind/id>` rewrites the `spec_hash` to match the code. It refuses a stub and a page whose text equals `origin/main`'s (use `--text-unchanged "why"` if the change truly needs no doc change). Do this after editing the text, never instead of it.
5. A removed thing: delete its page (the nightly audit lists orphans).

## Changing the checker needs Flynn's approval

The check itself and the lists it reads are protected: the paths in `.github/gem-protected-paths.txt` (`tools/gem-check/`, this README, and the `gem.rs` file of each crate that holds a list). A pull request that touches any of them fails the `gem-guard` step of the required `ci` check, which prints the protected paths it changed, unless the PR carries the label `flynn-approved`. The PM adds that label only after Flynn approves in chat; no one else adds it. Adding or removing the label re-runs CI. Adding an entry to a list (a new op, flag or key) is such a change too: the list is where the thing becomes known to GEM.
