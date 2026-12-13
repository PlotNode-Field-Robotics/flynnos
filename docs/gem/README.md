# GEM pages

GEM is FlynnOS's help system (design: `docs/design/ui.md` section 6). This folder holds the pages and `gem-check` (in `tools/gem-check`) keeps them true. This is the minimal first format; the generator, `gem://` MCP resources and pager of U-3 (#78) build on it.

**Rule (Flynn, 2026-12-06):** every new or changed FlynnOS thing ships with its GEM page in the same PR (F-032 #5). A full audit also runs nightly, and Flynn approves changes to the checker and its lists (below).

## What needs a page

`gem-check` reads the code's own registries, not the source text:

| folder | one page or section per | read from |
|---|---|---|
| `mcp-tool` | MCP tool | `flynnos_mcp::tools::catalog()` |
| `mcp-prompt`, `mcp-resource` | MCP prompt (`orient`), read-only MCP resource (the card, the current rules, the syntax guide) | `flynnos_mcp::wake::{prompts, resources}` |
| `plan-op` | plan/apply op type | `flynnos_items::plan::OPS` (name and spec version), plugin `OpSpec`s (tickets, assets, projects) |
| `registry` | `get @...` registry | `flynnos_mcp::core::REGISTRIES`, `flynnos_tickets::REGISTRIES`, `flynnos_assets::REGISTRIES`, `flynnos_projects::REGISTRIES` (name and spec version) |
| `item-kind`, `status`, `link-type` | item kind, each of its statuses, link type | `Schema::kinds()`, `flynnos_tickets::kinds::KINDS`, `flynnos_projects::kinds::STAGE_STATUSES` (and `waiting`), `Schema::link_types()` |
| `cli` | `flynnosd` command and flag, `flynnos-mcp` flag | `flynnosd::cli::{COMMANDS, FLAGS}`, `flynnos_mcp::cli::FLAGS` (each with its help text) |
| `config-key` | config key | `flynnosd::config::KEYS`, `flynnos_config::gem::KEYS`, `portal_live::config::{CONNECTOR_KEYS, TERMINAL_KEYS}` (each with type and default) |
| `web-screen` | Portal web screen (an address in the app) | `gem_check::surface::WEB_SCREENS`, kept equal to the screen files in `web/src/screens` (one per screen) by a test |

The old keyboard-driven terminal app (`flynnos-ui-core`, `flynnos-ui-tui`, `portal`) has no pages: the web Portal replaced it (F-056) and its UI action, screen and lens pages and the per-screen combined pages were removed (FT-700).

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

`checked: <hash> by <who>` says a second AI read exactly this text (below). `spec_hash` is the first 16 hex digits of the SHA-256 of the thing's spec, written out explicitly (never a `Debug` dump). `text_unchanged: <reason>` is the optional one-time exception below. A page containing `TODO: write` is a stub.

## A page or a section

Small things do not get a page of their own: a status is a section of its kind's page, an option of its command's page, a setting of its part of the settings file (F-083). The fixed list is `tools/gem-check/src/layout.rs`; `gem-check list` prints the page each thing is a section of.

A section is a heading with a marker straight under it, and runs to the next heading of the same or a higher level:

```
### fixing
<!-- gem: status/bug.fixing | 122a83e8f3724659 -->

Someone is working on the fix now.
```

- The marker names the thing and carries its `spec_hash`. `--stamp status/bug.fixing` rewrites it, with the same refusals as for a page. `--text-unchanged` adds `| unchanged: why`.
- Every old name still opens: `get @gem/status/bug.fixing` and the Portal address give just that section. The page gives everything.
- Sections do not go inside sections.
- Some pages are about no single thing and only hold sections (`command/`, `settings/`, `guide/`). They are checked from the moment they exist.
- **Moving over, a few pages at a time:** until its bigger page holds it, a thing may keep the page of its own it has now. Delete that file in the same change that adds the section. A section must be written: a `TODO: write` cannot move in.

## What a good page is

`gem-check` refuses a new or changed text (F-083, FT-704) when one of these is true. Old pages are left alone until someone changes them; `gem-check rules` lists what each would need.

**Every page and section**
- It opens with a plain sentence that says what the thing is or does. Repeating the name does not count, and neither does a summary that does.
- It has an example, in a code block, that uses the real name (statuses, links, prompts and resources need none; a screen has an Example part).
- Every command, option, change (`op`), kind of record and link to another page in it exists, and so does every setting in the examples of a settings page. Write links as `../folder/name.md`.
- It is not nearly the same text as another one's.
- It has no filler such as "coming soon".

**The code's own line.** Straight under the heading, `--stamp` writes what the code knows: `Use:` for a command, `Value:` for a setting, `Address:` for a screen, `Writes:` for a tool. Do not write it by hand. A new line there does not count as an updated text.

**Parts a page must have,** as `##` headings:

| Page | Parts | And |
|---|---|---|
| Portal screen | What you can do, Example, See also | what happens offline |
| Kind of record | Fields, Example, See also | every field by name; its statuses are sections |
| AI tool, agent change (`plan-op`) | What it needs, What comes back, When it fails, Example, See also | a tool: every argument by name |
| Lookup list (`registry`) | What comes back, Example, See also | |
| Command family | See also | each command: a line `Changes: nothing, it only looks` or `Changes: ...` |
| Settings | Example, See also | whether a change needs a restart |

Anything else (limits, why it exists) only when there is something to say. There is no minimum length.

**A second AI reads it.** The AI that wrote a page never approves it. Another one, a cheap model is fine, runs `gem-check review <file>`, answers the questions there from the page alone, compares the page with the code, and sends it back or runs `gem-check --checked <file> --by <model>`. Any later change to the text, and a "no text change needed", asks for a new check.

**Honest limit:** the program can tell that a check was recorded, not that it was done well or by someone else.

## What the hash covers, and what it does not

| thing | spec |
|---|---|
| MCP tool | name, title, description, input schema, annotations |
| item kind | name, prefix, parents, every field (name, type, required, description) |
| status, link type | kind and status with group; name, acyclic, description |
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
  - **Sections:** a marker that cannot be read, a section about nothing registered, a thing written twice, and a section in the wrong page all fail.
  - **Things added or changed** against `origin/main` (no base page, the base page's hash differs from the code's, or it moved into another page) also: the page text differs from the base page's (a new hash alone is not an update) and it is a good page as described above. An edited text is checked the same way, even when its thing did not change.
  - **Second AI:** every page file with new text carries a `checked` line for exactly that text.
  - **Unfinished things** (`TODO: write`) may only go down in number.
  - **No doc change needed?** `--stamp <kind/id> --text-unchanged "why"` writes `text_unchanged: why` into the page. `pr` accepts it once, also for an older page that is below today's rules, and prints it for the reviewer. The second AI has to agree, so the page needs a new check; the next stamp drops it, and a reason already on `main` excuses nothing.
  - A base that has this README but no pages, or a base page that does not parse, is an error, not a first run.
  - Failures say what is missing and the path to create.
- **Nightly** (`gem-check audit`, non-blocking, one issue "nightly: GEM audit"): everything, including orphan pages (pages whose thing no longer exists), stale pages, the total stub count, and how many older pages are below today's rules. That debt does not block PRs.

## Your workflow

1. Add or change the thing. `cargo run -p gem-check -- list` shows the pages you owe.
2. `cargo run -p gem-check -- outline <kind/id>` prints what to fill in, for a page or a section. It writes nothing: unfinished pages never go into the repo.
3. Write the page.
4. `cargo run -p gem-check -- --stamp <kind/id>` rewrites the `spec_hash` to match the code. It refuses a stub and a page whose text equals `origin/main`'s (use `--text-unchanged "why"` if the change truly needs no doc change). Do this after editing the text, never instead of it.
   A spec change that touches every page of one kind (say a new optional property on all tools) needs one command, not one per page: `cargo run -p gem-check -- --stamp-kind mcp-tool [--text-unchanged "why"]` restamps every stale page of that kind with the same refusals; pages already current are left alone.
5. Have an AI that did not write it run `review` and `--checked` (above).
6. A removed thing: delete its page (the nightly audit lists orphans). Added or removed pages need no list: the `flynnos-gem-pages` build script reads the folder.

## Changing the checker needs Flynn's yes

The check itself and the lists it reads are code-owned by Flynn (`.github/CODEOWNERS`): `tools/gem-check/`, this README, and the `gem.rs` file of each crate that holds a list. Anyone who wants to change them asks Flynn first. **GitHub does not enforce this today:** agents open pull requests under his account, and the branch rules do not require a code-owner review. A separate account for agents would make a real lock possible (FT-708). Adding an entry to a list (a new op, flag or key) is such a change too: the list is where the thing becomes known to GEM.

How the approval happens (F-032 #5):
- Flynn's yes to a list change is asked in chat first: the agent says in plain words what is being added to the docs check's lists and recommends yes or no, and he answers there. The question and his answer are recorded in his source notes (the private design repo's `docs/source/`), not in this repository.
- Approvals so far (F-036 #4): the `config-key` entries for `flynnos.toml`, the assets entries, and the attach, detach and upload entries.
- **New sources for the lists** are folders and registries as they appear; the ones approved since the first version are: config (`flynnos_config::gem::KEYS` and the `flynnos` commands, `docs/gem/cli/flynnos_*`), assets (kinds, ops, rules, registries from `flynnos-assets`), and attach/detach and the upload settings (`flynnos-mcp --blobs`, `--blob-quota`, `--upload-root`). A new list needs its own approval; a new entry in an approved list needs one too.
- **Nightly:** `gem-check audit` runs the full check every night and files one "nightly: GEM audit" issue; it never blocks a merge.
