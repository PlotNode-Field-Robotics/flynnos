# FlynnOS UI: design (v0, kept as history)

**Superseded (F-056): the web Portal (`web/`) replaced the native Mac app and its text screens, and their code was removed on 2026-12-22.** The rest of this page is the design they were built from, kept for its reasons. Nothing below describes something you can build or run today.

Status: **main view and tickets view built; viewer and Knowledge Store UI next** (build order in §7, F-035). The main view was designed and approved in F-018 (issues #88 to #95); the tickets view in F-020 to F-022. Items on hold are listed in §8. The rest of this document is the earlier direction (batch 1, Flynn's words in everything-app `docs/source/2026-12-05-ui-1.md`) and is not final until he agrees to each piece.

Names (F-019): see `docs/design/names/names-of-the-grid.pdf`. GRID (`gridd`, replaces `flynnosd`), TRON, DISC, TRAIL, CLU (was SARK/LASER), SENTRY (was USER RIGHTS), FLYNN KEY, I/O TOWER, RECOGNIZER, PORTAL (the shells), LIGHTCYCLE, DEREZ, OUTLANDS, ARCADE and GEM. The owner is "Flynn".

Research behind it:
- `docs/research/ui-architecture.md`: core and shells, Rust UI, images in a terminal, keyboard patterns.
- `docs/research/ui-look.md`: plotnode.io tokens, three visual directions, themes as modules.
- `docs/research/man-pages-2027.md`: the GEM docs system.

## 1. What Flynn asked for

- **Minimal:** everything on screen earns its space.
- **Modular, Arch-style:** add only what you want; the core systems are the only required parts.
- **Mac desktop first.** The iPhone and a local web view come later, each a different view into the same system.
- **A UI core that provides details to view modules.**
- **Keyboard-first:** vim keys, link hints (one key per link), Cmd-K.
- **A terminal look on steroids:**
  - sleek, with thin lines and i3-style gaps;
  - "riced";
  - ASCII art and flows;
  - 80s/90s, BBS and early-Linux spirit;
  - plotnode.io's style.
- **Open PDFs, pictures and other files inside the UI and close them, all from the keyboard.**
- **A man-pages system for the whole OS, designed for 2027.**
- **Adjustable text size,** and easy to read.

## 2. Layers

```
L4 PORTAL     shells: Mac window (first) · terminal over SSH · LAN web · iPhone (later)
L3 lenses     tickets · assets · projects · knowledge · S.A.W. · GEM · themes   ← modules, install what you want
L2 ui-core     the shared UI core: pure Rust, no I/O
              layout tree · view-model nodes (small fixed set) · ONE actions registry
              keymaps as data · data requests · focus/hints · theme roles · text size
L1 GRID       gridd: the API + MCP; the UI is just another client of TRON, like Claude
L0 kernel     TRON · DISC (CLU rules and SENTRY rights run inside TRON)
```

- **The core describes, the shells draw.**
  - The core follows the Crux / Elm pattern: event → update → view-model.
  - We test `crux_core` first and adopt it if it fits, otherwise build our own on the same pattern.
  - The view vocabulary stays small, to avoid a "god protocol": list, table, detail, form, tree, graph, chart, media, text, status, palette, overlay.
- **One actions registry drives everything:**
  - the vim keys and modes;
  - `f` link hints, computed in the core so every shell gets them;
  - the `:` / Cmd-K palette, which shows each action's key;
  - which-key popups;
  - the key-help footer;
  - GEM pages: every action carries a page id.

  Defining an action once gives all of them.
- **Lenses are plugins of the UI.** Each lens registers its screens, actions and keys. Installing the tickets plugin brings the tickets lens; leaving it out leaves no trace.
- **The UI never writes on its own.** Every change goes through TRON like any other client, with the same previews, receipts and provenance.

## 3. Stack (recommendation, to confirm by prototype)

- **Screens are written once, with ratatui.** It is the main Rust terminal-UI library (0.30 is modular, and widgets build on `ratatui-core`).
- **The Mac shell is a native GPU window that draws ratatui's grid,** plus:
  - a media layer for images, PDF pages and video frames, drawn as real GPU images on the grid, with zoom;
  - tachyonfx for subtle motion;
  - optional shader effects (a CRT look as a toggle).

  This avoids the limits of real terminals and gives exact control over fonts and text size.
- **The same screen code runs in two other shells:**
  - in Ghostty over SSH, which supports kitty's image protocol, so images still work;
  - in a browser via ratzilla (WASM), for the LAN web view.

  That makes one codebase for three of the four views.
- **iPhone (later):** a thin Crux-style Swift shell over the same core, or the LAN web view first. The phone gets its own small layouts (quick capture, today) from the same core.
- **Fallback if the grid feels limiting:** GPUI (Zed's engine) plus gpui-kit. We'll do one short side-by-side comparison before committing.
- **Licences:** avoid AGPL and GPL in the product (for example tdf, the Rust PDF viewer, is AGPL, so we learn from it but don't build it in).

## 4. Look: three directions (theme modules)

The core has a fixed set of **colour roles**: backgrounds, lines, text levels, accents, states, and provenance tags. Every shell reads roles, never raw colours.

A **theme is a module.** It is a file with:
- the palette, with 16- and 256-colour fallbacks;
- borders and spacing;
- fonts;
- motifs;
- motion (as data).

Importers turn existing palettes into themes (Catppuccin, Tokyo Night and others). User overrides sit on top. Themes switch live, and a CI check tests contrast.

**Text size is global, outside every theme.** ⌘+ / ⌘- changes it, it is remembered per screen, and every theme honours it. Contrast is checked with APCA, a contrast method that works for dark themes: body text must reach Lc 75 or more, with a high-legibility variant.

| | A. FIELD KIT (recommended default) | B. AMBER BBS | C. NEON TILING |
|---|---|---|---|
| Idea | plotnode.io carried into the terminal | a 1992 BBS on an amber screen | r/unixporn tiling setup |
| Background | `#07090C`, panes `#0B1015` | `#0D0A06` | `#0C0C14` |
| Text | `#E8E4D8` / `#CFCABC` | `#F2C46B` | plotnode light |
| Accents | cyan `#39E6F0`, amber `#FFC247`, danger `#FF4D4D` | amber `#FFB000` (green P1 sibling) | plotnode cyan and amber |
| Lines | 1-cell graphite hairlines, i3 gaps, borders only when more than one pane | double-line frames, `░▒▓` banners | rounded panes, wide gaps, pill status bar |
| Motifs | cyan viewfinder corners on the focused pane, `●` `·` `→`, faint grid; scanlines off | ANSI boot art, `[1]` hotkeys, optional scanlines | Nerd Font icons |
| Font | IBM Plex Mono (Chakra Petch for titles in the Mac shell) | IBM Plex Mono or a VGA-style font | any Nerd Font |

Sketch of the default (Field Kit), main screen:
```
 ⌜FLYNNOS⌝                          ● 3 OPEN · 1 BLOCKED                    12:04 MST

  ┌─ TICKETS · 14 ─────────────┐   ⌜─ FT-142 ───────────────────────────────────────⌝
  │ ● FT-142 modular ui core → │   │ MODULAR UI CORE: PROVIDER + VIEWS             │
  │   FT-139 man pages 2027    │   │ ──────────────────────────────────────────────│
  │   FT-137 theme module spec │   │ STATE in progress   HOLDER claude   PROJ flynnos│
  │ ▲ FT-131 kitty image view  │   │                                               │
  │   FT-128 link-hint layer   │   │ Core holds state; each view renders it.        │
  │                            │   │ FLOW  core ──→ lens ──┬──→ mac                │
  │                            │   │                       ├──→ iphone             │
  │                            │   │                       └──→ web                │
  │                            │   │ ATTACHED [a] wiring.pdf [b] bench.jpg  o open  │
  └────────────────────────────┘   ⌞───────────────────────────────────────────────⌟
  NORMAL │ tickets › FT-142                              ▲1  ⚠0  ◐ claude: idle  100%
  j/k move · ⏎ open · f hint · o open file · ⌘K command · space leader · ? help
```

**Motion and feedback:**
- effects last 150 ms or less, with an off / subtle / full switch;
- toasts are also saved to a `:messages` log;
- a vim-style status line, with a separate key-help footer;
- focus is never shown by colour alone.

## 5. Keyboard model

- **Modes:** normal, insert and command (`:`).
- **`space` is the leader key,** and a which-key popup shows what you can press next.
- **Hints:** `f` labels every link, item and pane with a letter, and `F` opens the target in a new pane.
- **Files:** `o` opens the attachment or file under the cursor in the media pane; `q` or `Esc` closes it. Inside the pane, `j`/`k` move and `+`/`-` zoom. PDFs page with `J`/`K`.
- **Panes:** `ctrl-w` plus h/j/k/l moves between panes; `z` makes a pane full-screen and back. Layouts are saved and named.
- **Palette:** `⌘K` or `:` searches every action, page and record.

## 6. GEM: man pages for 2027

GEM stands for Guide, Examples, Manual. There is no `man` alias.
- **Every command, MCP tool, query, kind, rule, connector and lens ships its own pages.**
  - People write only the name, an ELI5 line, the examples and the "why".
  - Everything else is generated from the code and schemas: keys, fields, rules, errors with fixes, links and backlinks, an in-page changelog, and a "verified at commit" footer.
- **Sections keep man's numbering, re-cut for FlynnOS:**
  1. commands
  2. MCP tools
  3. queries
  4. connectors
  5. kinds and formats
  6. tutorials
  7. concepts
  8. how-tos
  9. rules
- **Examples come first** and are runnable: `r` does a dry run first.
- **A CI check keeps the pages true:**
  - no item may be missing a page;
  - generated parts must match the code;
  - examples run against a test ledger;
  - the MCP tool descriptions are generated from the pages, so Claude and Flynn read the same truth.
- **In the UI:**
  - `?` shows the keys you can press now;
  - `??` opens this screen's page;
  - `K` opens the page for whatever is focused;
  - search works offline (tantivy).
- **Claude reads the same pages** over MCP at `gem://plugin/section/name`, with a ~150-token card view and a generated index.
- **SCAN, "explain this", works on any screen or record:**
  - the first layer is offline and built from data: which page applies, which rules passed, who changed it and why, and its history;
  - an optional layer has Claude retell it in plain words, citing its sources.
- **Packs:** each plugin ships its own GEM pack, so installing a plugin adds its pages and removing it takes them away.

## 6a. Main view (approved)
Approved in F-018; Flynn's words in everything-app `docs/source/2026-12-05-ui-2.md`. Mockups: `docs/design/mockups/main-view-r1/`.
- **Four panels:** System · ARCADE, Claude · Live (LIGHTCYCLE), Tickets, Logs.
- **Load screen** on start.
- **Full-screen LIGHTCYCLE on `m`** (Circuit plus Flight recorder).
- **Pop-up terminal on ⌘T**: Flynn's own full login shell on ARCADE, opened over ssh with his normal ssh config (his decision: the full shell, not toolkit-only). It is separate from the read-only `portal` MCP link.
- **Logs** (I/O TOWER feed) show info and above by default.
- **Tickets:** "waiting on Flynn" comes first, in amber.
- **Widgets are off by default.**

Still open: the index lens and the landing view (held, §8). One config file, `flynnos.toml`: `docs/design/config.md` (F-017, F-036).

**As built:** the Logs panel follows the newest line at the bottom (#200); the panels run on live ARCADE data; the System panel shows the Up list (one line per checked target, worst first; a capital letter opens its details; F-046, docs/design/plugins.md).

## 7. Build order (UI)

F-035 #1 sets the order, one right after the other: assets (#49, built, #216) and ticket attachments (#51, WP-8a built, #215; preview worker #55/#217 merged; `resources/read` #222 pending) → the shared viewer/editor (F-024, #209) → the Knowledge Store (#207) → a Projects roadmap skeleton (#50). Alongside only: real data in the system panel (#212, pending), the GEM docs viewer (#78) and the single config file (`flynnos.toml`, #84; phase 1 built, `docs/design/config.md`).

**Done:**
- Main view: stats, logs, the Claude feed, the arcade toolkit, the pop-up terminal, the UI core and the Mac window (#88 to #95, #120).
- Tickets view T-1 to T-5 (#109 to #119) and the live tickets view with writes (#191); logs follow the newest line (#200).
- CI checks (F-040): the UI tour with a screenshot per step (#199) and the key sweep of every key in every reachable state (#213); the sweep's findings are being fixed in #219. Only a crash or ARCADE refusing something because of what the UI sent blocks a merge.

**Next, in order:** viewer build (#209), then Knowledge Store UI (#207, design pending, §6e), then the Projects skeleton (#50).

**Alongside:** system panel data (#212), GEM docs viewer (U-3, #78). U-2 theme modules are held (§8).

**Later:** the LAN web view, which needs sign-in first (F-007, F-015); then iPhone quick capture.

## 6b. Tickets view (approved: F-020, F-021, F-022)
Mockups: `docs/design/mockups/tickets-view-r1/` (8 screens). Spec: `tickets-spec.md` §11.
- **Two views, `v` switches:** list + full ticket, and status lanes (Ideas, To do, In progress, Blocked / Waiting, Needs Flynn, Done). One lane per open ticket: Needs Flynn, then Blocked / Waiting, then its status lane. Closed tickets always sit in Done; canceled ones show dimmed.
- **Editing:** any part of a ticket. One-field edits apply at once with undo; a preview shows only for knock-on effects. Clashes are per field.
- **Also in v1:** quick capture (`i`, paste many lines), `n` new (kind first), the question panel (1–8), field editors, link/asset picker, search `/`, jump `#`, saved views, bulk select (`x`), "since you looked", the clash banner, ⌘+/− text size.

## 6c. Shared viewer and editor (approved: F-024)
Mockups: `docs/design/mockups/viewer-r1/`. Design: `viewer.md`. One viewer/editor for tickets, knowledge, GEM and Projects: PDF marks with a dark page, text/Markdown with live preview, GEM pages with marks and favourites, spreadsheet cells. Claude's edits apply without Flynn's approval unless he has the file open.

## 6d. Keys (F-022, F-023 #6)
`space` leader · `?` keys · ⌘T pop-up terminal (his own full login shell) · `K` GEM page · `x` select · `D` close/done · `<` `>` move a card · `J`/`K` viewer pages · `R` release a claim · `/` search · `#` jump. Keys are scoped (global → screen → panel → overlay); core keys (`space`, `?`, ⌘K, `:`, ⌘Q, `f`) can't be taken by a plugin.

## 6e. Knowledge Store: the human side (wants, design pending)
Flynn's wants from 2026-12-06 18:04 (everything-app `docs/source/2026-12-05-bootstrap-1.md`), summarized. This is **not designed or decided**: Flynn wants to discuss the design before it is built (18:25), and the design doc comes after that discussion. Nothing here is a spec.
- **Landing page:** a search box at the top (filters by the same granularity as tickets), a category index on the left, favourites on the right, a "most used" box and a "recently used" box (ten each) in the middle.
- **Favourites:** he can star the items he uses most.
- **Windows:** an article opens in a floating window like the ⌘T terminal; an attachment that can be viewed opens in the viewer as another floating window on top of it; adding or editing an entry opens a create/edit window (possibly reusing the tickets editors).
- **Keys:** Vim-style scrolling, and link hints (the `f` pattern) so every link can be followed from the keyboard.
- **History:** an article records when it was last updated, by whom and what changed, and keeps a few earlier versions (he suggested the last three to five) to roll back to.
- **Who writes:** Claude creates and maintains almost everything; Flynn edits now and then.
- **Claude's side:** the MCP can fill out a whole article in one call, with atomic and batch writes like tickets.
Direction already decided: F-034 and F-035. Research: `docs/research/knowledge-store/`.

## 8. Held for later (F-035 #3) and next designs
Held, not built now (one epic with tickets in Sea):
1. **Tron load screen.**
2. **Index landing screen** (the index lens).
3. **Widgets.**
4. **Themes** (U-2, the theme modules).
5. **Text size.**

Next designs:
1. **Projects** (the visual playground plugin), after the Knowledge Store.
2. Widgets and the Index lens (landing view), when Flynn describes them.

## 9. Open questions for Flynn
More will follow as he adds concrete wants.
