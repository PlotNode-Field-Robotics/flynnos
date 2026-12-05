# GEM: FlynnOS's "man pages, but 2027" (research + design draft)

> Note: this research note uses some pre-reset names (GAMES, FLYNN KEY, SPACE PARANOIDS, P13, R11). In today's repo: "GEM CHECK" is an ordinary CI job; there is no FLYNN KEY (owner proof is a Touch ID signature, F-015); SPACE PARANOIDS is the `virtual-arcade` workflow. docs/design/ui.md is the source of truth.

Status: research and a proposal from Claude, 2026-12-05. Nothing here is decided. It answers Joshua's ask in `docs/source/2026-12-05-ui-1.md`: "The ENTIRE OS should have a MAN Pages type system as well but think 2027 with this and research and come back with a wicked cool design for the man pages system."
It builds on P13 (every feature ships ELI5 help, in-app viewer with highlight and underline, CI blocks a feature without help) and the "Help viewer" row in `docs/design/modular-grid.md`.

---

## 1. What the research says (short)

**Why man pages last.** They are always there, offline, one word away, and they ship with the software, so they match the version you run. Every page has the same anatomy (NAME, SYNOPSIS, DESCRIPTION, OPTIONS, … SEE ALSO) and lives in a numbered section (1 commands, 2 system calls, 3 library, 4 devices, 5 file formats, 6 games, 7 overviews, 8 admin) ([man-pages(7)](https://man7.org/linux/man-pages/man7/man-pages.7.html)). `apropos` searches page names and descriptions through an index that `mandb` keeps fresh ([apropos(1)](https://man7.org/linux/man-pages/man1/apropos.1.html)). Weak spots: EXAMPLES sits near the bottom of the standard order, there are no real links, and nothing stops a page drifting away from the code.

**GNU Info** added links: nodes, menus, cross-references and index search ([Info](https://www.gnu.org/software/texinfo/manual/info-stnd/info-stnd.html)). More powerful, less loved: its navigation was awkward.

**Examples first won.** tldr is "simplified, example based and community-driven man pages"; its Rust client tealdeer needs the network only to update its cache ([tealdeer](https://github.com/tealdeer-rs/tealdeer)). `eg` shows your own examples first ([eg](https://github.com/srsudar/eg)); bro pages rank examples by votes ([bropages](http://bropages.org/)); cheat.sh unifies tldr and others behind `curl cht.sh/tar` ([cheat.sh](https://github.com/chubin/cheat.sh)).

**Runnable examples.** navi fills `<arg>` holes from live suggestions ([navi](https://github.com/denisidoro/navi)); Warp workflows are named, parameterised, searchable commands ([Warp](https://docs.warp.dev/knowledge-and-collaboration/warp-drive/workflows)); Runme runs Markdown code blocks ([Runme](https://github.com/runmedev/runme)).

**Offline browsers.** A Dash/Zeal docset is HTML plus a SQLite `searchIndex(name, type, path)` table ([Kapeli](https://kapeli.com/docsets)).

**No drift (Rust).** rustdoc runs doc-comment code blocks as tests, with `#` hidden lines and `should_panic`/`no_run`/`compile_fail` ([rustdoc](https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html)). trycmd tests `$ cmd` blocks in `.md` files against real output; `TRYCMD=overwrite` refreshes snapshots ([trycmd](https://docs.rs/trycmd/latest/trycmd/)). clap_mangen emits ROFF man pages from `clap` ([clap_mangen](https://docs.rs/clap_mangen/latest/clap_mangen/)). mdBook has search and `mdbook test` ([mdBook](https://rust-lang.github.io/mdBook/)).

**Structure.** Diátaxis: tutorials and how-tos serve doing, reference and explanation serve understanding ([Diátaxis](https://www.diataxis.fr/start-here/)).

**Docs for AI.** llms.txt is a Markdown index (H1, summary, H2 link lists, `.md` twins of pages) ([llmstxt.org](https://llmstxt.org/)). MCP resources are URI-addressed, with RFC 6570 templates, subscriptions and `audience`/`priority`/`lastModified` annotations ([resources](https://modelcontextprotocol.io/specification/2025-11-25/server/resources)); prompts are user-picked slash commands ([prompts](https://modelcontextprotocol.io/specification/2025-11-25/server/prompts)); tools carry `inputSchema`/`outputSchema`, and errors should be actionable ([tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)). Anthropic: describe tools as to a new hire, namespace names, offer concise/detailed `response_format`, return names not UUIDs, test with agent evals ([Anthropic](https://www.anthropic.com/engineering/writing-tools-for-agents)).

**In-context help.** which-key shows available keys "as you type" a prefix ([which-key](https://github.com/folke/which-key.nvim)); qutebrowser's `:hint` labels every link with keys ([qutebrowser](https://qutebrowser.org/doc/help/commands.html)); vim's `K` opens help for the word under the cursor.

**Search, languages.** tantivy: Rust, BM25, facets, mmap, "tiny startup time (<10ms)" ([tantivy](https://github.com/quickwit-oss/tantivy)). Fluent/fluent-rs allows "asymmetric" translations ([Fluent](https://projectfluent.org/)).

**Takeaway:** keep man's always-there, one-anatomy, versioned-with-code core; add examples first, good links, runnable holes, tested examples, an offline index, and MCP resources so one source serves Joshua and Claude.

---

## 2. The name

**GEM**, short for **G.E.M. = Guide, Examples, Manual.** In TRON: Legacy, Gem is the Siren who meets Sam when he first lands on the Grid and guides him through it, which is what help is for. It sits next to SIREN in the naming table.
- `gem <thing>` opens a page. `man` stays as an alias, for muscle memory and because Joshua said "man".
- **SCAN** is "explain this": point at anything and GEM tells you what it is, why it is there, and what the rules say.
- **GEM CHECK** is the GAMES job that proves the pages are true (§5).
- Alternatives: **ZUSE** (the Grid's info broker; CASTOR already uses him) or **ABLE** (the mentor in TRON: Uprising).

---

## 3. Sections, re-cut for FlynnOS

The man-page numbers stay, so they feel familiar. Each one is mapped to Diátaxis.

| § | Holds | Diátaxis | Example |
|---|---|---|---|
| 1 | Commands (palette, CLI and keys) | reference | `gem 1 ticket.new` |
| 2 | MCP tools (what Claude can call) | reference | `gem 2 tickets_create` |
| 3 | BEAM queries (read API) | reference | `gem 3 beam.tickets.open` |
| 4 | LIGHT CYCLES (hardware connectors) | reference | `gem 4 pikvm` (man §4 was devices too) |
| 5 | Kinds, manifests and config formats | reference | `gem 5 ticket` |
| 6 | **GAMES**: hands-on tutorials (man §6 was games) | tutorial | `gem 6 first-ticket` |
| 7 | Concepts: how and why | explanation | `gem 7 ledger`, `gem 7 isos` |
| 8 | Admin and recipes: backup, TOWER, restore | how-to | `gem 8 restore-from-usb` |
| 9 | **LAWS**: LASER and SARK rules | reference | `gem 9 ticket.one-owner` |

Every page also carries short **RECIPES** (how-to snippets), so a how-to is never more than one jump away.

---

## 4. Page anatomy

Examples come first and ELI5 sits on top. The machine fills in the facts; humans write only the why and the examples.

| Block | Who writes it | Source |
|---|---|---|
| Header: name, §, plugin@version, trust label | generated | manifest |
| **NAME**: one line, also the apropos line | human, length-linted | front matter |
| **ELI5**: 2–3 plain sentences (P13) | human | page body |
| **EXAMPLES**: 3–5, tested, with `<holes>` like navi's | human, CI-run | fenced `gem-example` blocks |
| **KEYS**: keys that work here | generated | keymap registry |
| **SYNOPSIS / FIELDS**: args, types, defaults, "since x.y" | generated | Rust types → JSON Schema |
| **LAWS**: rules that apply here | generated | LASER rule pack |
| **DOORS**: capabilities, read-only or writes, needs FLYNN KEY? | generated | manifest + MCP annotations |
| **ERRORS**: every error with its fix | generated + human fix line | error enum |
| **LINKS**: see-also plus live backlinks ("used by 14 tickets") | generated | link graph via BEAM |
| **HISTORY**: changelog in the page | generated + human "why" | schema/rule diff + D-### |
| Footer: source hash, "verified by GEM CHECK @ commit" | generated | CI |

**Source format:** Markdown with TOML front matter, kept next to the code in each public repo (`software/<plugin>/gem/*.md`). Generated blocks are markers like `<!-- gem:fields -->`; a human never edits them. Example blocks use trycmd style (`$ flynn ticket new "Fix gate" --due fri` followed by the expected output), or an MCP call as JSON with the expected `structuredContent`.

**Versioning per plugin.** Pages ship inside the plugin's release as a **GEM pack**: pages, a prebuilt tantivy segment and an `llms.txt` fragment, signed with the release (PERMANENCE CODE). Install a plugin and its pages appear; remove it and they leave. That is the Arch way: `apropos` only finds what you have installed. Pages are build output, not ledger records, **so no new kind is needed.** Joshua's highlights and underlines *are* records, so they need a kind (see the questions).

**Changelog in the page.** CI diffs the schema and rule pack against the last release and writes the lines for you ("`due` field added in 0.3.0", "LAW one-owner tightened in 0.4.0, D-131"). In the pager, a line that changed since Joshua last read the page gets a `●` mark.

**Localisation, later:** English is canonical; a translation stores its source hash and shows "stale" when it no longer matches. UI strings use Fluent.

---

## 5. Pages that can't lie: GEM CHECK (a GAMES job, free Actions, public repos only)

1. **Coverage:** every command, MCP tool, BEAM query, kind, LAW and connector in a manifest has a page. A missing page is a red check. This is P13, made specific.
2. **Freshness:** CI regenerates every `gem:` block and fails on any diff, so a hand edit or a stale schema cannot merge.
3. **Examples run:** each `gem-example` runs against a fixture ledger on SPACE PARANOIDS (the ARCADE twin) and must match its snapshot, trycmd style. MCP examples must also validate against `outputSchema`. Rust API pages use plain doctests.
4. **Lint:** every schema field has a description, NAME fits on one line, ELI5 is under the length limit, and no link dangles.
5. **One source for Claude:** each MCP tool's `description` is *generated from its page* (NAME plus "use when…"). The words Claude reads when it calls a tool and the words Joshua reads in the pager cannot drift apart.
6. **Cold-read test (R11):** a committee of cheap models (BASICS) gets only the page and a task ("file a ticket due Friday linked to the TOWER epic"). If they fail, the page is unclear and the check fails, advisory at first. This follows Anthropic's advice to test tools with real agent evals.

Changing GEM CHECK is a CI/judge change (FLYNN KEY); writing pages is ordinary plugin work.

---

## 6. How Joshua reads it (TUI)

- `?` **anywhere**: which-key overlay of keys that work now; `??`: the current screen's page.
- `K` on any focused record, field, command or error opens its page (vim's `K`).
- `f`: **link hints**, qutebrowser style; `F` rapid mode.
- `/` `n` `N` search; `]]` `[[` sections; `e` examples; `gr` backlinks; `Ctrl-o` back.
- `r` on an example fills its `<holes>` navi-style and runs a **dry run**; real writes go through the normal command and confirm.
- `v` select, then `h` highlight or `u` underline (P13).
- **Cmd-K** / `gem -k <words>`: offline tantivy search (BM25, fuzzy, facets by § and plugin); a few MB, mmapped, fine on the 2 GB CM4.
- The Mac `flynn` CLI also ships ROFF pages (clap_mangen): `man flynn-ticket` works anywhere.

## 7. How Claude reads it (MCP), the same source

- Resource template: `gem://{plugin}/{section}/{name}{?view}`, where `view` is `card` (about 150 tokens: NAME, use-when, synopsis, one example), `full`, `examples`, `schema` or `history`. Annotations: `audience: ["assistant"]` on card views and `["user"]` on ELI5, plus `lastModified`. `listChanged` fires when a plugin is installed.
- `gem://llms.txt` is generated in llms.txt format, so the top-level map costs one read.
- Tools: `gem_search(query, section?, response_format)` and `gem_scan(target)`. Prompts `/explain` and `/howto` appear as slash commands.
- Every tool error returns `see: gem://…#errors` with the fix line, so Claude corrects itself from the same text Joshua reads.

## 8. SCAN: "explain this" for any screen or record

`?` then `s`, or `gem_scan` for Claude. First a deterministic, offline, no-AI layer: for a **screen**, its page and each widget's NAME; for a **record**, its kind page, LAWS passed or blocked, provenance (P6), TRAIL history and links. An optional **Ask** layer has Claude retell it in ELI5, citing `gem://` URIs.

---

## 9. Mockups

**A page (`gem 2 tickets_create`)**
```
┌─ GEM ─ §2 MCP TOOL ──────────────────── tickets@0.4.1 ─ ◆ verified ─┐
│ tickets_create — file a new ticket in the ledger                    │
├─────────────────────────────────────────────────────────────────────┤
│ ELI5  Makes a to-do card. It gets a number, an owner and a due      │
│       date, and it can hang off an epic so you never lose it.       │
│                                                                     │
│ EXAMPLES ─────────────────────────────────────── [r] run (dry) ──── │
│  1 ▸ new ticket due Friday                                          │
│    $ flynn ticket new "<title>" --due fri                           │
│  2 ▸ under an epic, tagged                                          │
│    $ flynn ticket new "Fix gate" --epic <epic> --tag tower          │
│  3 ▸ as Claude (MCP)                                                │
│    tickets_create {"title":"Fix gate","due":"2026-12-11"}           │
│                                                                     │
│ KEYS   n new   e edit   K help on field   f hint links              │
│ FIELDS title str·req   due date·opt (since 0.3.0 ●)   epic ref      │
│ LAWS   ⚖ ticket.one-owner   ⚖ ticket.due-not-past       [a] all     │
│ DOORS  writes ledger · no network · no FLYNN KEY                    │
│ ERRORS E_PAST_DUE → pick a date from today on                       │
│ LINKS  [a]5 ticket  [s]9 ticket.one-owner  [d]6 first-ticket        │
│        ↖ used by 14 tickets · 2 recipes                             │
│ HISTORY 0.4.0 one-owner tightened (D-131) · 0.3.0 +due              │
└─ src 9f3c2e1 · GEM CHECK ✓ 2026-12-05 ──────── ? keys  q quit ─────┘
```

**`?` on the tickets screen (which-key)**
```
                  ┌─ keys: TICKETS ───────────────────┐
                  │ n  new        /  filter           │
                  │ e  edit       g  go… ▸            │
                  │ x  close      K  page for focus   │
                  │ s  SCAN this  ?? page for screen  │
                  └───────────────────── esc ─────────┘
```

**SCAN on a record**
```
┌─ SCAN ─ TCK-0412 "Fix gate" ────────────────────────────────────────┐
│ IS     a ticket (§5 ticket)       IN epic TOWER-G1                  │
│ BY     Claude (MCP) · 2026-12-05 14:02 · why: D-131 follow-up       │
│ LAWS   ✓ one-owner   ✓ due-not-past   ✗ none blocked                │
│ TRAIL  created → owner set → due moved Fri→Mon                      │
│ LINKS  ← TOWER-G1   → note N-77                                     │
│ [a] ask Claude for ELI5 (online)    [K] kind page    [esc]          │
└─────────────────────────────────────────────────────────────────────┘
```

**Same page as Claude sees it (`?view=card`)**
```
tickets_create (§2, tickets@0.4.1): file a new ticket.
Use when: user wants a tracked to-do. Not for notes (notes_create).
In: title str*, due date?, epic ref?, tags [str]?
Ex: {"title":"Fix gate","due":"2026-12-11"}
Laws: ticket.one-owner, ticket.due-not-past. Errors: gem://tickets/2/tickets_create#errors
```

**Search (`Cmd-K` or `gem -k due`)**
```
 › due▌                                        §: all ▾  plugin: all ▾
   §2 tickets_create        file a new ticket in the ledger
   §9 ticket.due-not-past   a due date can't be in the past
   §1 cal.remind            remind me before something is due
   §8 move-many-dues        recipe: shift every due date in an epic
```

---

## 10. Fit with earlier decisions

- **P13:** GEM is P13's help viewer and CI block, made concrete. No conflict.
- **Kinds:** pages stay out of the ledger; only highlights need a new kind (FLYNN KEY, §6.2 of modular-grid.md).
- **Manifest:** a `gem` block in the manifest is a spec change, so Joshua approves it.
- **Actions:** GEM CHECK runs in the public code repos only.
- **App Safety:** dry runs and DOORS only *describe* safety; enforcement stays in `docs/app-safety/`.

## 11. Questions for Joshua (yes/no)

No outside AI has reviewed this yet, so each question has only Claude's recommendation.
1. Name it **GEM** (`man` kept as an alias)? Claude: yes.
2. Keep man's numbered sections, re-cut as in §3 (6 = GAMES tutorials, 9 = LAWS)? Claude: yes.
3. Should MCP tool descriptions be *generated from the page*, so Claude's view and yours can't drift? Claude: yes. This is a spec change.
4. Should GEM CHECK block merges on coverage, freshness and examples now, with the cheap-model cold-read test advisory only at first? Claude: yes. This is a CI change.
5. Store your highlights and underlines as a new ledger kind (FLYNN KEY), rather than as a local file on each device? Claude: yes, so they follow you from the Mac to the phone.
