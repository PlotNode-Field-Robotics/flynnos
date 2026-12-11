# GEM pages

GEM is FlynnOS's help system (design: `docs/design/ui.md` section 6). This folder holds the pages and `gem-check` (in `tools/gem-check`) keeps them true. This is the minimal first format; the generator, `gem://` MCP resources and pager of U-3 (#78) build on it.

**Rule (Flynn, 2026-12-06):** every new or changed FlynnOS thing ships with its GEM page in the same PR (F-032 #5). A full audit also runs nightly, and Flynn approves changes to the checker and its lists (below).

## What needs a page

`gem-check` reads the code's own registries, not the source text:

| folder | one page per | read from |
|---|---|---|
| `mcp-tool` | MCP tool | `flynnos_mcp::tools::catalog()` |
| `mcp-prompt`, `mcp-resource` | MCP prompt (`orient`), read-only MCP resource (the card, the current rules, the syntax guide) | `flynnos_mcp::wake::{prompts, resources}` |
| `plan-op` | plan/apply op type | `flynnos_items::plan::OPS` (name and spec version), plugin `OpSpec`s (tickets, assets, projects) |
| `registry` | `get @...` registry | `flynnos_mcp::core::REGISTRIES`, `flynnos_tickets::REGISTRIES`, `flynnos_assets::REGISTRIES`, `flynnos_projects::REGISTRIES` (name and spec version) |
| `item-kind`, `status`, `link-type` | item kind, each of its statuses, link type | `Schema::kinds()`, `flynnos_tickets::kinds::KINDS`, `flynnos_projects::kinds::STAGE_STATUSES` (and `waiting`), `Schema::link_types()` |
| `cli` | `flynnosd` command and flag, `flynnos-mcp` flag | `flynnosd::cli::{COMMANDS, FLAGS}`, `flynnos_mcp::cli::FLAGS` (each with its help text) |
| `ui-action`, `ui-screen`, `ui-lens` | UI action (with its keys), screen, lens | `flynnos_ui_core::Model` registry plus the installed lenses |
| `config-key` | config key | `flynnosd::config::KEYS`, `flynnos_config::gem::KEYS`, `portal_live::config::{CONNECTOR_KEYS, TERMINAL_KEYS}` (each with type and default) |
| `web-screen` | Portal web screen (an address in the app) | `gem_check::surface::WEB_SCREENS`, kept equal to the screen files in `web/src/screens` (one per screen) by a test |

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

## Combined pages for people (F-042)

The per-thing pages are for CI checks and agent lookups. For people, `cargo xtask gem-combine` builds one page per screen from the ui-action pages, with one fixed template, into `docs/gem/screens/<screen>.md` (`tickets`, `logs`, `gem`, and `ui` for the keys that work everywhere). They are committed (readable on GitHub), embedded in the ARCADE build like every page (the `flynnos-gem-pages` crate lists `docs/gem` at build time, nothing to regenerate), and `get @gem` serves them as kind `screens`.

- **Do not edit them.** Edit the ui-action pages and run `cargo xtask gem-combine`; `cargo xtask gem-combine --check` and `gem-check pr` (so CI) fail when one is stale.
- **Every `ui-action` page needs a `group:` line** in its front matter: one of `move`, `open`, `create`, `change`, `filter`, `questions`, `finish`, `global` (shown as Move, Open & read, Create, Change, Filter & views, Questions, Finish, Global, in that order on every screen). `gem-check` fails a page without one. The list is `flynnos_ui_core::gem::groups`, shared with the viewer, where a letter on a key page jumps to the group.
- **Page shape:** title, one-line purpose and the count; jump links to the groups with their counts; a cheat-sheet table of the whole screen; the details of each group (key, name, what, example, why) with back-to-top links; a key legend. Inside a group the first key sorts a-z, then Shift, then Ctrl, then leader sequences (`space t`), then everything else (symbols, `enter`, arrows); next/previous pairs stay together. Output is deterministic: no dates, fixed order.
- **What a page needs to read well:** the action page's first paragraph is "what", then `Example:` and `Why:` paragraphs.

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
2. `cargo run -p gem-check -- seed` writes stubs for new things. A new `ui-action` page also needs its `group:` line.
3. Write the page (replace the `TODO: write` line).
4. `cargo run -p gem-check -- --stamp <kind/id>` rewrites the `spec_hash` to match the code. It refuses a stub and a page whose text equals `origin/main`'s (use `--text-unchanged "why"` if the change truly needs no doc change). Do this after editing the text, never instead of it.
   A spec change that touches every page of one kind (say a new optional property on all tools) needs one command, not one per page: `cargo run -p gem-check -- --stamp-kind mcp-tool [--text-unchanged "why"]` restamps every stale page of that kind with the same refusals; pages already current are left alone.
5. A removed thing: delete its page (the nightly audit lists orphans).
6. Changed a ui-action page or its group? `cargo xtask gem-combine`. (Added or removed pages need no list: the `flynnos-gem-pages` build script reads the folder.)

## Changing the checker needs Flynn's review

The check itself and the lists it reads are code-owned by Flynn (`.github/CODEOWNERS`): `tools/gem-check/`, this README, and the `gem.rs` file of each crate that holds a list. A pull request that touches any of them needs his approving review on GitHub before it can merge (the main branch rules require a code-owner review). Adding an entry to a list (a new op, flag or key) is such a change too: the list is where the thing becomes known to GEM.

How the approval happens (F-032 #5):
- Flynn's yes to a list change is asked in chat first: the agent says in plain words what is being added to the docs check's lists and recommends yes or no, and he answers there. The question and his answer are recorded in his source notes (the private design repo's `docs/source/`), not in this repository.
- The GitHub code-owner review is the mechanical gate that follows. Approvals so far (F-036 #4): the `config-key` entries for `flynnos.toml`, the assets entries, and the attach, detach and upload entries.
- **New sources for the lists** are folders and registries as they appear; the ones approved since the first version are: config (`flynnos_config::gem::KEYS` and the `flynnos` commands, `docs/gem/cli/flynnos_*`), assets (kinds, ops, rules, registries from `flynnos-assets`), and attach/detach and the upload settings (`flynnos-mcp --blobs`, `--blob-quota`, `--upload-root`). A new list needs its own approval; a new entry in an approved list needs one too.
- **Nightly:** `gem-check audit` runs the full check every night and files one "nightly: GEM audit" issue; it never blocks a merge.
