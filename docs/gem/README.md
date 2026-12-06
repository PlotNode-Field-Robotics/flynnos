# GEM pages

GEM is FlynnOS's help system (design: `docs/design/ui.md` section 6). This folder holds the pages and `gem-check` (in `tools/gem-check`) keeps them true. This is the minimal first format; the generator, `gem://` MCP resources and pager of U-3 (#78) build on it.

**Rule (Flynn, 2026-12-06):** every new or changed FlynnOS thing ships with its GEM page in the same PR.

## What needs a page

`gem-check` reads the code's own registries, not the source text:

| folder | one page per | read from |
|---|---|---|
| `mcp-tool` | MCP tool | `flynnos_mcp::tools::catalog()` |
| `plan-op` | plan/apply op type | `flynnos_items::plan::OPS`, plugin `OpSpec`s |
| `registry` | `get @...` registry | `SYSTEM_REGISTRY`, `logs::REGISTRY`, `Schema::registries()` |
| `item-kind`, `status`, `link-type` | item kind, each of its statuses, link type | `Schema::kinds()`, `flynnos_tickets::kinds::KINDS`, `Schema::link_types()` |
| `cli` | `flynnosd` command and flag, `flynnos-mcp` flag | `flynnosd::cli::{COMMANDS, FLAGS}`, `flynnos_mcp::cli::FLAGS` |
| `ui-action`, `ui-screen`, `ui-lens` | UI action (with its keys), screen, lens | `flynnos_ui_core::Model` registry plus the installed lenses |
| `config-key` | config key | `flynnosd::config::KEYS`, `portal_live::config::{CONNECTOR_KEYS, TERMINAL_KEYS}` |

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

`spec_hash` is the first 16 hex digits of the SHA-256 of the thing's machine-readable spec (an MCP tool's name, description, schema and annotations; a UI action's keys, scope and title; a kind's fields; and so on). A page containing `TODO: write` is a stub.

## What CI does

- **Pull requests** (`gem-check pr`, a step of the `test` job, seconds): only things added or changed against `origin/main`. A thing is added if the base has no page for it, changed if the base page's `spec_hash` differs from the code's. For each: the page exists, its `spec_hash` equals the code's, its text differs from the base page's (a changed thing needs a text update, not just a new hash) and it has no `TODO: write`. Failures say what is missing and the path to create.
- **Nightly** (`gem-check audit`, non-blocking, one issue "nightly: GEM audit"): everything, including orphan pages (pages whose thing no longer exists), stale pages and the total stub count. Existing stubs are debt: they do not block PRs, but nobody may add one.

## Your workflow

1. Add or change the thing. `cargo run -p gem-check -- list` shows the pages you owe.
2. `cargo run -p gem-check -- seed` writes stubs for new things.
3. Write the page (replace the `TODO: write` line).
4. `cargo run -p gem-check -- --stamp <kind/id>` rewrites the `spec_hash` to match the code. It refuses a stub and a page whose text equals `origin/main`'s (`--allow-same-text` if the change truly needs no doc change; say why in the PR). Do this after editing the text, never instead of it.
5. A removed thing: delete its page (the nightly audit lists orphans).
