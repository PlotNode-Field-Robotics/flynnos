# FlynnOS decisions

New list for the `flynnos` repo, started 2026-12-05. Older decisions in the private design repo are history; only those that shape the code carried over here are restated below.

## F-001 (2026-12-05): normal repo and what carries over
- FlynnOS is a normal Rust repo: CI on every PR (format, lint, tests on Linux x86, Linux arm64 and macOS, dependency and license check), merge when green, one review per PR. (Since then macOS tests left CI: FT-1693, `scripts/mac-tests.sh`.)
- Background testing on free runners never blocks a merge: the virtual ARCADE, mutation testing, proofs, a nightly private-data check, and the Smoke bots.
- Commits are under Joshua's name, in UTC. No private data on GitHub. Free Actions only. Rust first. The GitHub Project is kept current, and every PR is linked to it.
- Carried over from the old code: the DISC ledger (envelope header, hash chain, append, replay, Store trait), DISC's SHA-256, the append-only file store, and TRAIL (upcasters and projections).

## F-002 (2026-12-05): tickets first, AI first
- Stage 1 is tickets plus the MCP link. Claude does about 99% of ticket work, so the MCP interface is the main product.
- Design flow: Joshua's wants arrive in batches, then a research round, then a prototype mockup, then his agreement, then the build.
- Standards to build against: MWS (all writes), MCP 2026-07-28, and, where hardware is driven, Hardware Write Safety 0.1 and Anthropic's Model Hardware Standard.

## F-003 (2026-12-05): one MCP engine with S.A.W.
FlynnOS and S.A.W. share one write-safety MCP engine. The S.A.W. team is asked to split the generic parts into a shared crate; FlynnOS builds its item store and ticket model on top of it.

## F-004 (2026-12-05): ticket model, round 1
1. Three optional dates: start (hidden until then), planned, due (hard deadline).
2. A ticket's kind decides its extra fields and its own statuses; every kind maps its statuses onto shared groups (backlog, todo, active, waiting, done, canceled).
3. Assets as their own items: agreed in principle, design being worked through (tickets.md 4.6).
4. Recurring tickets: due by calendar rule, time since last done, or a meter (miles, hours), whichever first; the next copy opens when the last one closes.
5. An epic is a ticket of kind epic, with children under it through a parent link. A project is its own, larger item that holds many epics and tickets, finishes, and will get more features later.
6. Subject only; no separate name field. Category is a dropdown, shape to be settled.

## F-005 (2026-12-05): private-data report goes to the private repo
The nightly private-data check posts only a count publicly. The detailed report (places) is filed as an issue in the private design repo, PlotNode-Field-Robotics/everything-app.

## F-006 (2026-12-05): Projects is its own plugin
Projects is a separate plugin, not part of tickets. It is an AI-first visual playground: flow charts, design layouts, roadmaps, brainstorming, design notes linked to parts of a project (3D prints, plugin designs, circuit boards for S.A.W. or TABLE, ESP32/Pi breadboard wiring). Claude must be able to do anything in it that Joshua can. Tickets and epics link to a project through the shared link model. Amends F-004 #5: the project is a Projects-plugin item, not a ticket-plugin item. Design to follow after research.

## F-007 (2026-12-05): agent identity is self-asserted until stage 2
The MCP server takes the agent name from the client, either the `--agent` flag or a header. This is accepted while the server listens only on loopback (stage 1, on the Mac).

Two weaknesses follow, both accepted for now:
- Anyone holding the shared HTTP token can act as another agent and release that agent's claims.
- Anyone who also knows another agent's claim key can replay it to get that agent's claim token.

Per-agent authentication is required before any listener opens to the LAN (stage 2, ARCADE).

## F-008 (2026-12-05): assets
- The name is "asset". Assets are first-class FlynnOS items with IDs, types, nesting, details, append-only meter readings, lifecycle, and links (tickets.md 4.6).
- The rule for what becomes an asset is agreed, explicitly including phones, cameras (Ring), generators (Honda, Champion), the fridge and freezers. These carry manuals and may have sensors.
- Where an asset is: a location on the asset, chosen from a list of places (Kitchen, Garage, ...). See tickets.md 4.6.
- Claude suggests assets but never creates one quietly. Imports (Home Assistant, Eero, Victron/Solar Assistant) all arrive unconfirmed. Claude does a first pass and confirms what it can, each with a confidence score. Joshua approves the rest.
- FlynnOS's own hardware is tracked as assets from day one.
- Later: readings pushed by the devices themselves (issue filed), for example ESP32 LoRa units in the vehicles.

## F-009 (2026-12-05): Projects plugin, round 1
1. Boards are stored as JSON Canvas (the open format Obsidian uses), with FlynnOS extensions.
2. No tldraw, because of its license. FlynnOS builds its own canvas; Excalidraw may come later for freehand sketches.
3. Boards change through DISC plan/apply, with no CRDT for now (Loro is the option later).
4. Heavy design tools (KiCad, OCCT-based CAD) run only as optional helpers, on the Mac or on demand, never always-on on the CM4.
5. Tools are loaded per project, on demand. The MCP server and Claude suggest the tools that fit the project at hand (for example WireViz/Wokwi for an ESP32 wiring job, build123d/OpenSCAD for a 3D print, KiCad/atopile for a board). Cloud helpers (Wokwi simulation, Zoo text-to-CAD) are opt-in.

## F-010 (2026-12-05): asset location from radio
Asset location can also come from radio: ESP32 devices, LoRa, Meshtastic and BLE signals. Location readings record where the reading came from (receiver, signal strength, GPS where available), like any other reading. A design for which receivers and decoders to use comes with stage 6 and 8 research.

## F-011 (2026-12-05): ideas, batch everything, where tickets are reachable
1. **Ideas** are a simple ticket kind, `idea`: subject, a short body, the three dates, tags, what sparked it, and links. Capturing one must be the fastest action in the system.
2. **Every agent turn is batch and atomic, not just writes.** Every MCP tool where it makes sense takes any number of targets: reads, history, comments, claims, releases, edits, closes, tags. All-or-nothing writes go through plan/apply, as today. Reads come back in one call with a budget. This applies to every FlynnOS plugin's MCP tools.
   - Gap found in the current server: `history` and `comment` take one item, `release` takes one claim, and `find` takes one query. These get batch forms.
3. **Reach:**
   - basic ticket functions on Joshua's iPhone 15 Pro, quick idea capture first;
   - the full system on the Mac;
   - a local-only web address reachable from any computer on the home network.
   Light and dark themes, dark by default; clean, fast, easy to read, with adjustable text size. The look and feel is settled in the FlynnOS-wide UI discussion, which comes next.
   - Opening it to the LAN needs real per-user and per-agent sign-in first (F-007).

## F-012 (2026-12-05): ticket spec, owner points (tickets-spec.md §9)
All five accepted as recommended:
1. `capture`, `comment` and `record` write in one call. They only create or append, use the same idempotency and journal, and skip plan then apply.
2. A stale version is not a conflict when only merge-safe changes happened in between and they don't overlap. Merge-safe changes are tags, links, comments, readings and attachments.
3. Category has two levels. The top level is the owner's; agents may add second-level codes; the default is `unsorted`.
4. A non-owner may confirm an imported asset only at confidence ≥ 0.9.
5. `in_project` is a link type, and a minimal project item exists now, owned by the Projects crate.
## F-013 (2026-12-05): FlynnOS runs on local Phoenix time
FlynnOS and ARCADE use a configurable home time zone. For Joshua's install the default is `America/Phoenix`: Arizona time, no daylight saving.

Every date a person sees or sets uses the home zone:
- due and start dates;
- recurrence rules ("every day at 09:00");
- warning windows;
- the web view, briefs, notifications and logs shown to people.

Someone else running FlynnOS changes one setting.

Internally the ledger keeps exact instants (UTC timestamps), so changing the setting never rewrites history. Dates are shown and calculated in the home zone.

Commit timestamps don't matter to Joshua (relaxes the old "commits in UTC" rule). Commits stay under his name.

## F-014 (2026-12-05): build the kernel now, proofs for the kernel only
1. **The kernel becomes its own wave (K), built now next to links,** so every plugin writes through it. It has four parts:
   - `flynnos-tron`: the only writer, with one commit path. It hosts the shared mws-engine and the DISC journal.
   - The plain-Rust rules layer (SARK/LASER). Plugins add rules, and rules can only tighten.
   - USER RIGHTS: cancel and export always work, and no rule may block them.
   - Provenance stamped on every write: outside < AI guess < research < document < Joshua.
2. **Proofs cover the kernel only:**
   - Kani runs nightly on DISC and TRON's commit path.
   - Property tests cover the rules layer.
   - Verus on DISC append comes later.
   - Everything else gets normal tests.

## F-015 (2026-12-05): kernel answers (kernel.md open questions)
1. Only the owner holds USER RIGHTS. An agent's cancel is an ordinary close that rules can refuse.
2. The owner's cancel beats any agent's claim and needs no version.
3. Cancelling an epic leaves its open children open and lists them by default, with an option to close them too in the same action.
4. Commenting is a third always-works right.
5. **No protected fact fields.** Agents do ~99% of the work and may change any field, as a person would. When an agent changes a field the owner last set, the write must carry a short reason, recorded with the change as a comment-like note. Provenance is still recorded on every field and shown in history. It informs; it never blocks.
6. **Owner proof is a signature from an owner key, never self-asserted:**
   - on the Mac: a Touch ID press, with a Secure Enclave key (the main path for now);
   - later on the iPhone: Face ID / passkey;
   - later on the S.A.W.: a physical, lit button.
   MCP can never stamp owner level without that proof. Claude's SSH access to the home network is a FlynnOS feature (policy-gated, audited), not a way around owner proof.
7. A new rule only stops new breakage; it never freezes old records or re-judges history.
8. **Logging and audit underneath everything.** The DISC ledger is the audit trail for every change: who, when, provenance, reason. Operational logging (structured, levelled, rotated, home-zone timestamps) covers the service, plugins and connectors for debugging. An audit query tool answers "who changed what, when and why".

## F-016 (2026-12-05): UI round 1
1. **Shape:** a UI core that only describes screens, lenses as add-on UI modules, shells that draw them.
2. **Mac first:** a GPU window that looks like a terminal. Reduced shells (Ghostty over SSH, LAN browser) come later and do less. More detail is coming from Joshua.
3. **Themes:** Field Kit (from plotnode.io) is the default. Amber BBS and Neon Tiling ship as the first example theme modules.
4. **GEM is the docs system,** with no `man` alias. Pages are generated and tested in CI, and Claude reads the same pages over MCP.
5. **First prototype:** the ticket list and detail on the Mac, with `f` hints, Cmd-K, which-key, an inline image and PDF, and text-size keys. Joshua will add more items to it.

## F-017 (2026-12-05): one config file, TOML only
Joshua's words: everything-app `docs/source/2026-12-05-ui-1.md` (13:55, 14:01, 14:10). Research: `docs/research/config-and-index.md`, plus Gemini, Grok and ChatGPT (Gemini picked Nickel; Grok and ChatGPT picked TOML).
1. **One file, `flynnos.toml`, defines the whole environment:** plugins, lenses and pins, themes, connectors, the landing view per device, layouts, keymaps, text size and time zone (the F-013 time zone setting lives here).
2. **TOML only.** Rust does everything else: defaults, per-device merging, checks, the preview, generations and rollback. There's no Nickel or other config language.
3. **Edits keep comments.** It's checked against the real Rust types, so an unknown key or a typo is an error.
4. **`flynnos apply` previews first.** Each line is marked: applies live / reload view / restart / needs Joshua's yes. Apply goes through TRON as one recorded change.
5. **Numbered generations.** `flynnos rollback N` is recorded as a new generation, so history is never erased. Only the setup rolls back, never data.
6. **Secrets by name only.** Values stay in the Mac Keychain or a store on ARCADE.
7. **Per-device sections** (Mac, ARCADE, iPhone) override the base.
8. **`--try 120`** undoes itself unless confirmed.
9. **Every option has a GEM page** showing which config line set it.
10. **Packaging: one crate, `flynnos-config`** (14:12). It holds the parsing (comments kept), the checks against the real types (plugins register their own settings types), per-device merging (one rule per setting, in Rust), the preview, generations, rollback, `--try`, and error messages. It is reached through the `flynnos` CLI (`apply`, `rollback`, `check`) and MCP tools (read, propose a change, preview); Claude never writes the file directly. TRON records each apply. It is not part of the kernel.
11. **The landing view is not designed.** It waits for Joshua.

## F-018 (2026-12-05): main view approved, start building it
Flynn's words: everything-app `docs/source/2026-12-05-ui-2.md` (15:03, 15:23, 15:28). Mockups: `docs/design/mockups/main-view-r1/`.
1. **Build the Mac main view now.** The UI hold (F-016) is lifted for this screen. Other UI waits until it is designed.
2. **Layout:** four panels — System · ARCADE, Claude · Live, Tickets, Logs — with a load screen, a full-screen Claude view on `m`, and a pop-up terminal on ⌘\`.
3. **Claude · Live:** the small panel shows Claude in the centre with tool groups around it. The full screen (Circuit plus Flight recorder) opens on `m`. Every state has a glyph and a line style, never colour alone.
4. **The pop-up terminal opens a shell on ARCADE.** The `arcade` toolkit takes `--json` and `--dry-run`, and the same commands are MCP tools.
5. **Logs:** one filtered feed for Flynn and Claude (MCP), showing info and above by default, with tabs per source, ×N for repeats and a visible line for dropped lines.
6. **Tickets:** "waiting on Flynn" comes first, in amber, then late, blocked, doing and to-do, with number keys to open each list.
7. **Widgets:** none are on by default.
8. **The owner is Flynn inside FlynnOS** (UI, prompts, "waiting on Flynn"). Git commits stay under his real name.

## F-019 (2026-12-05): the names of the Grid
Flynn's words: everything-app `docs/source/2026-12-05-ui-2.md` (15:23, 15:35). Explainer: `docs/design/names/names-of-the-grid.pdf`.
1. **The naming scheme.** System parts get Tron names and their crates drop the `flynnos-` prefix, like `disc` and `trail`. Plain plumbing keeps plain `flynnos-*` names, and so do the things Flynn uses every day (tickets, assets, projects, knowledge).
2. **The approved names:**
   - **GRID** (`gridd`): the service that runs everything. It replaces `flynnosd`.
   - **TRON**: the single writer.
   - **DISC**: the sealed record.
   - **CLU**: the rules layer, formerly SARK/LASER.
   - **FLYNN KEY**: the owner proof.
   - **I/O TOWER** (`iotower`): logging, audit and the log feed.
   - **RECOGNIZER**: the system monitor.
   - **PORTAL**: the shells, Mac app first.
   - **LIGHTCYCLE**: the live view of Claude's tool use.
   - **DEREZ**: the junk-data tester, replacing `flynnos-junk`.
   - **OUTLANDS**: radios and mesh in the field.
   - ARCADE and GEM stay as they are.
3. **Also approved (15:42):** **TRAIL** stays (the views built from DISC). **SENTRY** is the rights and provenance layer: who may do what, and who did what. It replaces USER RIGHTS.
4. **The owner is Flynn.** Renames of existing code (`flynnosd` → `gridd`, `flynnos-tron` → `tron`, `flynnos-junk` → `derez`) land in one PR once the builds in flight have merged. New crates use the new names from the start.

## F-020 (2026-12-05): tickets view, round 1 approved
Flynn's words: everything-app `docs/source/2026-12-05-ui-3.md` (15:46, 15:55). Mockups: `docs/design/mockups/tickets-view-r1/`.
1. **Two views, switched with `v`:**
   - list on the left with the full ticket on the right, filterable and sortable by every field, with saved views;
   - status lanes: Ideas, To do, In progress, Blocked, Needs Flynn, Done.
2. **One lane per ticket.** The order of precedence is Needs Flynn, then Blocked, then the ticket's status lane. Blocked and Needs Flynn are worked out, not statuses: blocked means the ticket has an open blocker; Needs Flynn means it is waiting on Flynn, or it is a question that has been asked.
3. **Flynn can edit any part of a ticket.** A single-field edit applies at once with undo. A preview shows only when an edit has knock-on effects: closing, unblocking others, spawning the next repeat, or ending Claude's claim. Every change goes through TRON with a receipt.
4. **Moving a card between lanes changes its status.**
5. **Attachments open in the shared viewer as an overlay.** The viewer is designed next (#100).
6. **Before building, the design gets a review for gaps.** Reviewers: Gemini, Grok, ChatGPT and a Claude reviewer. What they find becomes round-2 additions for Flynn to approve.

## F-021 (2026-12-05): tickets view round 2 (after the gap review)
Flynn's words: everything-app `docs/source/2026-12-05-ui-3.md` (16:06). Reviews: Gemini, Grok, ChatGPT and a Claude spec review (findings kept in the cloud workspace and summarised here).
1. **Version 1 adds:**
   - quick capture from anywhere, where pasting several lines makes one idea per line;
   - `n` asks the kind first, then only the required fields;
   - a question panel: keys 1–8 pick a choice, Claude's pick is highlighted, with room for a free answer;
   - editors for each kind's own fields: checklists, money, dates and repeats;
   - a link and asset picker;
   - full-text search and jump to an ID;
   - a "since you last looked" marker showing the changed fields and Claude's reason;
   - a clash banner;
   - bulk select (always previewed);
   - switching between saved views;
   - ⌘+/− text size;
   - a full key map in the actions registry.
2. **Lanes:**
   - Ideas takes the whole backlog group.
   - Blocked becomes "Blocked / Waiting", for waiting that isn't on Flynn (parts, weather).
   - Canceled tickets show dimmed in Done.
   - Every ticket is in exactly one lane.
3. **Clashes are per field.** Flynn's edit is refused only if Claude changed the same field. Otherwise it is planned again on top of Claude's change. A side-by-side view appears only on a real clash.
4. **Questions and claims:**
   - Answering a question clears "waiting on Flynn" on the ticket it was about.
   - Flynn can release Claude's claim without the claim token (owner beats claims).
5. **Undo is built now** on the interim engine, for the operations the tickets view uses. It does not wait for the S.A.W. engine.

## F-022 (2026-12-05): tickets view round 2 approved
Flynn: "Round 2 approved" (everything-app `docs/source/2026-12-05-ui-3.md`, 16:12). The round-2 screens are in `docs/design/mockups/tickets-view-r1/`:
- capture and new ticket;
- answering a question;
- since you looked, and a clash;
- field editors, the link picker and search.

The round-1 screens are updated with the review fixes:
- every ticket sits in a lane: Ideas takes backlog, the Blocked lane becomes Blocked / Waiting with a violet ■, and canceled tickets show dimmed in Done;
- the key map: `?` keys, `K` GEM page, `space` select, `<` and `>` move a card, `J`/`K` turn viewer pages, `R` releases a claim.

The tickets view can now be built, on top of the UI core (#92).

## F-023 (2026-12-05): MCP tool design (few tools, token budget)
Flynn's words: everything-app `docs/source/2026-12-05-ui-3.md` (16:34, 17:08). Research: `docs/research/tool-budget/` (MCP spec and clients, top MCP servers, agent research).
1. **Few general tools.** Plugins add operation types and registries to the existing tools, not new tools. System stats are read with `get @system`, and logs through `find`.
2. **Always loaded:** `brief`, `find`, `get`, `plan`, `apply`, marked `anthropic/alwaysLoad`. Claude's own tool search loads the rest. No home-made deferral marker and no tools/list paging tricks.
3. **The budget is measured in tokens, checked in CI:**
   - Always-loaded tools: 5,000 tokens or less (CI fails above 10,000).
   - Each tool: 650 tokens or less (raised from 600, FT-384, 2026-12-09), with its search words in the first sentence.
   - Server instructions: under 4,096 characters.
   - The whole catalogue: a warning at 15,000 tokens, a failure at 25,000.
   - The counts come from a committed snapshot made with Anthropic's `count_tokens`, so CI runs offline and free. This replaces the arbitrary 16,000-byte test.
4. **Free CI checks:**
   - tools/list comes out the same on every run;
   - no two tool descriptions overlap;
   - a retrieval test: sample requests find the right tool in the top 5 at least 95% of the time.

   A paid test of how well real Claude picks tools comes later, run by hand or on a schedule.
5. **Risky operations are flagged inside the `plan` preview.** There is no separate "dangerous apply" tool.
6. **Keys** (ui-3, 16:59): `space` stays the leader; select is `x`; close/done is `D`.
## F-024 (2026-12-05): the shared viewer and editor, round 1 approved
Flynn's words: everything-app `docs/source/2026-12-05-viewer-1.md`. Mockups: `docs/design/mockups/viewer-r1/`. Research: `docs/research/viewer/`.
1. **One viewer and editor for the whole system**, used by tickets, knowledge, GEM and Projects. One viewer service in GRID makes safe, cached previews; jailed workers open the files.
2. **PDF:**
   - highlight, underline, strike and notes, saved beside the PDF;
   - `E` exports a copy with the marks baked in;
   - `d` gives a dark page.
3. **Text and Markdown:** a vim editor with a live preview, plus `$EDITOR` handoff. HTML is shown through a safe, sanitized preview.
4. **GEM pages open in the viewer.**
   - Flynn can highlight, underline and add notes.
   - `b` stars a page; favourites, recent pages and marked pages sit in a side list.
   - Marks survive when a page is regenerated.
5. **Spreadsheets:**
   - cell edits, vim style, in v1;
   - only the edited parts of the file are rewritten;
   - Word paragraph edits come later.
6. **No approval bottleneck.** Claude's edits apply directly. A preview appears only when Flynn has the same file open. Otherwise the change shows up in "since you looked", with undo.
7. **Every edit is a recorded change through TRON,** with undo, and is the same operation for Flynn and for Claude (`plan`/`apply`).

## F-025 (2026-12-05): the answer field is Flynn's alone
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (18:49).
1. **The `answer` on a question is the one protected field.** Only a verified owner may set, change, unset or move it, by any path: update, create, kind change, `for_each`, bulk `where`, or undo. An answer is always really Flynn's.
2. **Every other field stays open to agents** (F-015 #5): an agent may change it, with a reason when Flynn set it.
3. **Top-level categories stay Flynn's** (F-012). That covers creating and archiving them. Agents may manage second-level categories.

## F-026 (2026-12-05): only Flynn closes an unanswered question
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (19:42).
1. **A question with no answer can only be marked answered or closed by a verified owner.**
2. **Agents may still cancel an unanswered question, with a reason** (as KR-001).
3. This closes the gap left by F-025, which protected only the `answer` field.

## F-027 (2026-12-06): S.A.W. keeps its own MCP front end for now
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 10:03, 10:18).
1. The shared part is the engine (mws-engine): both FlynnOS and S.A.W. decide write safety with the same code.
2. S.A.W. keeps `sawbones-mcp`; FlynnOS keeps `flynnos-mcp` on rmcp (the official Rust MCP SDK). Revisit when the next MCP spec version lands.

## F-028 (2026-12-06): the DISC tamper proof becomes lemmas plus a written induction proof
Flynn's words: same source (10:03, 10:18). Issue #142.
1. The bounded harness `chain_tamper_detected` (unwind 170) ran the runner out of memory in std's BTreeMap code; it is replaced.
2. Small Kani lemmas: record decode is canonical, different headers give different bytes, one replay step's checks (pure, no `State`).
3. A short written proof (`docs/proofs/chain-tamper.md`): two verifying ledgers that differ have different heads unless SHA-256 collides, for any length.
4. A nightly fuzz target tampers with real ledgers using real SHA-256.
5. Assumption: no SHA-256 collisions (as DISC already assumes). The induction step is checked by reading, not by a tool.

## F-029 (2026-12-06): FlynnOS on ARCADE, reached over SSH for now
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 11:00, 11:09).
1. FlynnOS's ledger service runs on ARCADE. The Claude app on the Mac starts `flynnos-mcp` on ARCADE through SSH (keys only, home network). Claude still uses FlynnOS through MCP; SSH is only the transport. Claude also keeps SSH to the Mac and ARCADE for maintenance.
2. No final decision on a remote connector. Research is running on a free, open-source OAuth design (remote MCP over the internet) for the phone and Claude on the web; revisit as needs arise.

## F-030 (2026-12-06): build remote MCP access at mcp.plotnode.io
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 11:28, 11:42, 11:51). Design: `docs/design/remote-mcp.md`.
1. Build design A: Cloudflare Tunnel to ARCADE, OAuth authorization server inside FlynnOS, host `mcp.plotnode.io` (Flynn sets up Cloudflare).
2. Approval is once per client connection, with an owner PIN on the consent page; everything behind that connector (Claude and its subagents) then works without prompts until revoked.
3. Access level is chosen per client on the consent page: Claude preselected to full agent access (never owner), other clients to read-only; scopes allow limited access for Grok and Grok bots later.
4. Grants live on ARCADE in a locked auth folder, outside the ledger and exports.
5. Refresh reuse grace: up to 3 within 30 seconds.
6. Claude Code's localhost login is built and tested, then shipped switched off.
7. An approval lasts at most 1 year (renewing silently inside that), then needs the PIN again.

## F-031 (2026-12-06): Claude has its own admin account on ARCADE
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 12:03).
1. Claude logs in to ARCADE as its own user `claude` (sudo), not as `flynn`.
2. Claude keeps full sudo. The remote-access PIN protects against outsiders, not against Claude; Claude's admin actions are audited (sudo logs, I/O TOWER).
3. The Claude app's MCP connection uses its own key on `flynn`'s account, locked to running `flynnos-mcp` only (no shell).

## F-032 (2026-12-06): PORTAL writes, owner proof, and the review gates
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 14:2x–16:10).
1. **PORTAL (Mac app) writes are attributed to Flynn the human.** Ordinary writes need no Touch ID. The role is `human`, never owner; the name `flynn` is reserved and only the key's forced command `--human flynn` sets it (#201; `docs/portal-live.md`, GEM page `cli/flynnos-mcp_--human`).
2. **Owner powers need owner proof.** Answering a question, closing an unanswered question, and releasing another's claim each need owner proof: one Touch ID per PORTAL session (**pending #70**: K-6 is not built, so today Flynn's owner actions run as `sudo flynnosd owner ...` on ARCADE, `docs/design/owner-local-root.md`).
3. **PORTAL ⌘T opens a full login shell on ARCADE as `flynn`.**
4. **Device design** answers per `docs/design/devices.md` v3.
5. **Review gates:** GEM pages are required on PRs; a full GEM audit runs nightly; CODEOWNERS makes Flynn the approver for changes to `gem-check` and its lists.
6. **UI testing:** start with a free GitHub Actions UI tour that produces screenshots. A spare MacBook plus a PiKVM test rig comes later.

## F-033 (2026-12-06): the nightly mutation run stays report-only
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 14:2x–16:10).
1. The nightly mutation run stays report-only.
2. Revisit once the survivors are worked through and the run finishes within its time cap.

## F-034 (2026-12-06): Knowledge Store direction
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 17:19 and 17:40).
1. **It is a knowledge store, not a file server.** Files are there because they carry knowledge (manuals, diagrams, a photo of a wiring diagram or the inside of a device, documents, firmware, a few small ROMs). No family photos, no bulk media; photos are few.
2. **Every stored file is individually addressable and linkable.** No "photo set" bundles: any single photo can link to an asset, a KB article or a ticket.
3. **The Knowledge Store is its own system** beside tickets, assets and GEM, linked to all of them (not merged with GEM).
4. **A file is not the knowledge.** Source documents, what a source says, what Flynn saw, tested procedures and disputes are recorded separately, each claim marked as source says / Flynn saw / tested / disputed, and each says which model, hardware revision or firmware it applies to.
5. **Storage:** rarely used files (e.g. ROMs) may be stored compressed and unpacked on use. Moving heavy files to a NAS and linking them from the article is a later upgrade, only if space becomes a problem.

## F-035 (2026-12-06): Build order through the Knowledge Store
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 18:04 and 18:16).
1. **Order, one right after the other:** assets (#49) and ticket attachments (#51, with the preview worker #55) → the shared viewer/editor (F-024, #209) → the Knowledge Store (#207) → a Projects roadmap skeleton inside FlynnOS (#50).
2. **Alongside only:** real data in the main view's system panel, the GEM docs viewer (#78) and the single config file (`flynnos.toml`, #84).
3. **Held for later** (epic + tickets, not built now): Tron load screen, Index landing screen, widgets, themes and text size.
4. **Tracking:** until the Projects skeleton exists, GitHub Project #3 holds the big picture and Sea holds the detail.

## F-036 (2026-12-06): Config, assets and attachments answers
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 19:03 and 19:06).
1. **Config (`flynnos.toml`):** Claude applies config changes itself. Only these wait for Flynn's yes: opening remote access, changing a device's credential, moving the data dir or changing store recovery, and the PORTAL terminal host. The split lives in one table (`plan::RULES`).
2. **Assets:** a maintenance ticket must be `about` an asset (TK-003 becomes a refusal). Agents may `ignore` an imported asset if they give a reason.
3. **Attachments:** real pdfium (pinned, sha256-verified) is downloaded in CI so the PDF preview path is tested. MCP `resources/read` serves blob bytes for `flynn://blob/sha256:…` ("it should have always been this way").
4. **Docs check:** the GEM list entries for config, assets, attach/detach and upload are approved.

## F-037 (2026-12-06): Sea of Possibilities, the ticket system
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 16:32, 16:43, 16:52).
1. **Name:** the FlynnOS ticket system on ARCADE is called "Sea of Possibilities", or **Sea**. A "sea ticket" is a ticket in it (`FT-n`).
2. **All tickets go in Sea,** including the FlynnOS build itself (the dogfood path).
3. **GitHub stays the code tracker.** Sea holds the plan, the reasons, the status and the design for the work, not code.
4. **PR number on done:** when a code ticket moves to done, the PR number goes in a comment on it. This is for software and code work only, not life tickets. The point is to find which ticket a PR (and so a behaviour change or breakage) came from.
5. **Until the internet MCP is live,** Claude manages other agents' Sea tickets and keeps them current as they report back; agents then switch to the online MCP.
6. **Writes show under their own names.** Claude's and every agent's writes show as that agent, never as `flynn` (the name is reserved for Flynn's own writes, F-032 #1).

## F-038 (2026-12-06): ticket detail standard
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 16:43, 16:50, 17:12).
1. **Goal:** every ticket is detailed enough to see how it relates to the rest of FlynnOS and to other things (S.A.W., solar, life, vehicles), and the standard is set now so it does not become debt.
2. **Six top-level areas,** created by the owner (top-level categories are the owner's, TK-010): `flynnos`, `saw`, `solar`, `home`, `vehicles`, `life`. Claude creates the sub-areas as needed.
3. **Each ticket gets** a category (its area or sub-area), at least two tags, a priority, a parent epic where one fits, and a body that says why it exists.
4. **Pilot, then retune:** Claude pilots the standard and backfills existing tickets, and it is retuned from that data before other agents use it. A Sea ticket tracks the retune for when the internet MCP goes live.
5. **Later, not now:** warnings when a ticket lacks the detail, once the pilot data is in.
6. **Tag and keyword conventions** (areas versus tags versus keywords): `docs/design/tickets.md` §7.

## F-039 (2026-12-06): backups
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 16:43, 17:19).
1. **Sea ledger, nightly on ARCADE at 03:17:** a verified export of the ledger; the last 14 are kept.
2. **The Mac pulls at 04:17** and verifies each file's sha256 before keeping it.
3. **Later:** an encrypted copy goes to Flynn's Cloudflare account (the one that serves the external MCP).
4. **Later:** the Knowledge Store goes onto two USB sticks, one that stays plugged into ARCADE and one that is swapped in for each backup and kept disconnected in a drawer.
5. **Never in a backup:** the `auth/` folder (remote grants and PIN hash, #162) and the secrets store (`<data>/secrets/`).
6. Design and restore steps: `docs/design/backups.md`, `docs/runbooks/restore-sea/SKILL.md`.

## F-040 (2026-12-06): the UI checks gate
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 17:49, 17:51).
1. **What runs:** the PORTAL UI tour (#199, screenshots) and the key sweep (#213: every key in every reachable state) run on every pull request that changes PORTAL or the UI core.
2. **What blocks a merge:** only a crash, or ARCADE refusing something because of what the UI sent. Everything else is reported to Flynn and turned into fixes (the first batch is #219).
3. **Revisit** once we see how noisy the reports are; more may be made blocking then (Flynn's call).

## F-041 (2026-12-06): Knowledge Store design answers, roadmap rules, viewer shipping
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 20:22 and 20:42).
1. **Knowledge Store:** each article gets a `KS-n` number and every stored file comes with an article; text search first (SQLite FTS5), meaning-based search added later in the background only if text search misses; keep every article text version and the last 5 versions of each large file; Claude keeps a starter tag list and proposes new tags rather than inventing them freely; Flynn's preferences article is pinned and read by Claude on every first connect.
2. **KB article pop-up** also shows "possibly related" articles based on shared tags, keywords and assets.
3. **Projects roadmap:** the unit is a **stage**; progress is calculated from its steps weighted by effort (each step links to a ticket or epic; done = closed); "waiting on an earlier stage" is set automatically from dependencies; dependency chips jump to that stage; a "path to done" highlight comes later. Flynn will discuss the rest of the design before it is built.
4. **Viewer:** the `@view` read path and the `revise` op join the GEM lists; ARCADE's build also ships the jailed preview service and a pinned, sha256-verified libpdfium.

## F-042 (2026-12-06): combined GEM pages for humans
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 20:49, 20:54).
1. Per-item GEM pages stay (CI checks and agent lookups). For people, a program builds one combined page per screen/lens from them, using one fixed template, deterministically (no dates, fixed order, byte-identical output).
2. Page shape: title + one-line purpose + count; jump links to groups (single-letter jumps in PORTAL); a cheat-sheet table of the whole screen; then details per group (key, name, what, example, dimmed why) with back-to-top links; key-notation legend at the bottom.
3. Order: groups in one fixed order on every screen: Move, Open & read, Create, Change, Filter & views, Questions, Finish, Global. Inside a group: sorted by key (a–z, then Shift, then Ctrl, then symbols), next/previous pairs kept together.
4. Combined pages are committed in the repo (readable on GitHub); gem-check on free GitHub Actions fails if any is stale. They are also embedded in the ARCADE build so they can be read locally with no internet.
5. Every ui-action GEM page gets a required `group` field from the fixed list, enforced by gem-check (GEM rules change, approved).

## F-043 (2026-12-06): the Knowledge Store is named The Codex; roadmap v1 built overnight
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 21:02–21:08).
1. The Knowledge Store is **The Codex**, shown in the app as **CODEX**. Article numbers are **CDX-n** (replaces KS-n in F-041). Code and docs say "Codex"; "Knowledge Store"/"KB" remain plain-language descriptions.
2. The Projects roadmap v1 is built straight from Flynn's design wants (2026-12-06 20:22), the Roadmap and Stage mockups and F-041.3. His review of the working v1 is the design discussion; changes come after.
3. For this overnight build only, Claude may add code-owned GEM list entries (gem.rs, gem-check) for The Codex, the roadmap, the shared viewer and combined GEM pages. Any other code-owned change still needs his yes.

## F-044 (2026-12-07): roadmap step and dependency rules; Touch ID owner unlock next
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-07 07:14 and follow-ups).
1. A step whose ticket is closed as won't-fix or duplicate (any non-done close) drops out of the progress math: it counts toward neither done nor total.
2. A deferred stage still blocks the stages that need it: "waiting on an earlier stage" stays while the `needs` link exists. To let a later stage go ahead, remove its `needs` on the deferred stage, or split the deferred stage so the later stage needs only the finished part.
3. The PORTAL owner unlock (Touch ID, F-032.2, GH #70, Sea FT-74) is **parked** (Flynn, 07:39: skip the fingerprint work for now; the focus is getting the OS working). The design draft stays in PR #251, unmerged. Until it exists, owner powers (incl. Codex pinning) run as `sudo flynnosd owner ...` on ARCADE.

## F-045 (2026-12-07): the real HA Yellow replaces Solar Assistant; Home Assistant plugin first
Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-07 11:38–11:45).
1. The freshly installed Home Assistant Yellow replaces Solar Assistant. Its first job is reading Flynn's two EG4 3000EHV 48 V charge controllers (today wired to the Solar Assistant Pi 5). No Solar Assistant plugin is built; the Pi 5 gets a new role later.
2. The Home Assistant plugin is built now, ahead of other device plugins (changes the devices.md order, which had Solar Assistant first). Main door: Home Assistant's own MCP server, reached through FlynnOS with the token kept only on ARCADE; Home Assistant's admin API (same token) for setup work MCP does not cover.
3. Claude also gets direct SSH to the Yellow for OS and hardware maintenance.
4. First setup is done by Claude in Flynn's Chrome after Flynn creates the owner account.
5. Before building, Claude writes down clearly what a FlynnOS plugin / connector is (Flynn: "we should think clearly about this").

## F-046 (2026-12-07): what a plugin is, and how "Up" is shown
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (11:54, 12:01).
1. A FlynnOS plugin is: a key-holding doorway (keys stay on ARCADE; Claude never handles them); a map of the thing (devices, entities, add-ons, settings, kept current); rules (free / needs Flynn's OK — anything touching the EG4s — / never); a record of every call in the FlynnOS ledger; one shape for every device so Claude and Grok see them alike; GEM pages and asset links.
2. Health, one status per plugin or device, worst problem first: reachable (ping or port), logged in (the key still works), doing its job (one small real read), data fresh (last good reading recent; e.g. EG4 numbers unchanged for 10 minutes = stale).
3. Main view, left under System: one line each, e.g. `● HA Yellow · Up · 18 ms · just now`; the word is **Up**; a failure line says why.
4. The same check runs for every networked thing, plugin or not (ARCADE, Macs, NUC, Solar Pi, PiKVM); each asset gets a "last seen" time.
5. Checks every 30–60 s, backing off while something is down; important things (EG4s, Home Assistant) down for a while are raised in "waiting on Flynn", later also by ntfy; a device being updated shows "updating", not broken.

## F-047 (2026-12-07): our own EG4 3000EHV reader/writer replaces Solar Assistant; who may write
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (12:25, 12:41, 12:43). Findings: everything-app `docs/design/eg4-reader.md`.
1. No bridge from Solar Assistant and no side-by-side run: the Pi 5 is being freed. The EG4 cables move to the HA Yellow.
2. FlynnOS builds its own Rust EG4 3000EHV-48 Home Assistant add-on (Modbus RTU, 9600 baud, slave 1), "whatever it takes". It does full read **and** write of every register the map marks writable, and is published on GitHub so others can use it.
3. Writes ship **off** (`allow_writes`). Remote on/off (reg 420) has its own separate switch (`allow_power_control`). Every write is range-checked, read back and logged.
4. Claude and agents never write to the EG4s without Flynn's physical OK plus a cited safety case (the standing rule, reconfirmed). Flynn writes freely from Home Assistant.

## F-048 (2026-12-07): temporary Home Assistant token until the vault exists
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (12:46, 12:55).
1. Exception to "Flynn creates all tokens": Claude created one long-lived HA token, `claude-temp-delete-after-vault`. It is kept only on ARCADE at `/etc/flynnos/keys/ha-temp-token` (root, 0600). The value is never printed, logged or committed.
2. It is used for HA API and MCP work until Vaultwarden is running. Then Flynn creates the real token, stores it in the vault, and watches Claude delete this one (in HA, plus the file on ARCADE).
3. The public EG4 add-on moves to its own repo once it is verified working on the bench.

## F-049 (2026-12-07): no extra gating on EG4 settings; EcoFlow via developer keys
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (13:41).
1. The EG4 add-on keeps exactly two switches: `allow_writes`, and `allow_power_control` for reg 420 only. No other settings get extra gating ("I know what I am doing with it and what can break"). Don't propose more safety add-ons for his own use of the write side.
2. The EcoFlow Delta Pro 3 (plus extra battery) joins Home Assistant through EcoFlow's official developer API keys (cloud), not Bluetooth, because the unit moves between the house build, the caravan and the shed. Flynn creates the keys.

## F-050 (2026-12-07): Home Assistant dashboards, locations and own code
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (14:45–15:23). Design notes: everything-app `docs/design/ha-dashboards-sme.md` and `ha-theme-plotnode.md`.
1. Claude may install third-party code (Marketplace integrations, cards, add-ons) for this work (14:45).
2. Locations: HA floors = buildings (House, Utilities Shed, Pole Barn, Pump House, Caravan, …), areas = spots inside, labels = systems. Build them in HA now; once FlynnOS has places, sync HA → FlynnOS once, then FlynnOS → HA from then on.
3. Views: Overview, Live Power, Batteries, Solar Charts, Totals (Energy dashboard), Security (Ring), Systems (ARCADE, Up status, network). Visually rich: icons and colors; the look is plotnode.io's gritty 80s Tron (Sawbones palette), more than PORTAL.
4. Own code where the community falls short: a FlynnOS power-flow card (two EG4s, each inverter's AC output to the house, bank with BMS SOC, EcoFlow, charge rate, full at / lasts until, PV vs forecast, inverter temps and status); a live force-directed network map (all radios); a FlynnOS eero plugin in Rust (nodes, clients, which eero, band and signal, usage).
5. Import Solar Assistant's 21-month archive (CDX-2) into HA long-term statistics.
6. Batteries: a round-robin reader (connect, read, disconnect) instead of one held connection per pack; the EcoFlow over BLE (no developer keys).
7. Later: a LAN traffic monitor; a local weather station and forecast tie-in; the pump-house Victron and gate systems.

## F-051 (2026-12-07): batteries stopgap, EcoFlow model, eero as an HA app, rustls, caravan load
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (15:33–16:23).
1. Batteries: batmon-ha (third-party) is the stopgap round-robin reader for the 6 packs on the Yellow (15:33 "YEp"). The own reader comes later on an ESP32 Bluetooth-to-network bridge that Flynn builds once S.A.W. is on the bench (Sea FT-111). RS485 to the packs is dropped for now.
2. The EcoFlow is the **original DELTA Pro** (3.6 kWh) with one extra battery, not a Delta Pro 3 (16:05). This corrects the model named in F-049.2. Whether to write an own Rust BLE reader is still open.
3. The eero reader runs as a Home Assistant app on the Yellow (16:23 "Yes that makes more sense to me"). Its MQTT topics stay usable by ARCADE's network monitor later.
4. Rule 4 wording: Flynn's R4 is "Rust first; other languages only when needed, and record why". The stricter "no C" text in CLAUDE.md was agents' own wording. Rustls (with `ring`) is allowed for HTTPS; shelling out to curl is dropped (16:23 "Yes please!"). Dependencies stay vetted, with a reason, passing `cargo deny`; still no openssl.
5. The EG4 output currently feeds the **Caravan** (30A RV plug); dashboards show it there. It moves to the house later; Shelly meters may split it later.

## F-052 (2026-12-07): EcoFlow over local Wi-Fi, full control, Bluetooth fallback
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (16:29, 16:33).
1. The EcoFlow DELTA Pro's local Wi-Fi port 8055 (unencrypted, no login, found 16:30) is the primary path. FlynnOS builds its own Rust Home Assistant app for it.
2. Full read **and** control: every field and every control the unit supports. Same pattern as the EG4 app: `allow_writes` ships off for people installing from GitHub, Flynn turns it on, every write range-checked, read back and logged, no other gating (F-047, F-049).
3. Fallback: the ready-made Bluetooth integration (ha-ef-ble) takes over when the Wi-Fi app stops. Flynn enters his EcoFlow login for it himself.

## F-053 (2026-12-07): HA app images built on GitHub; HA test bench in CI
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (16:45–16:53).
1. FlynnOS Home Assistant app images (EG4, eero, EcoFlow, Dashboards) are built on GitHub runners (arm64 for the Yellow, amd64 too) and published to GitHub's container registry; the apps' `config.yaml` points at those images, so the Yellow pulls instead of compiling.
2. A GitHub Actions job runs real Home Assistant Core and Mosquitto with fake devices (EG4 Modbus, EcoFlow port 8055 replay, eero API) and the dashboards in HA's real frontend. Every app passes it before it is installed on the Yellow. The Supervisor install step and real hardware stay on the property.
3. Reminder (SO-4, R2a): every test GitHub can run runs there; the Mac fast path is only for queued macOS jobs; local runs only for real hardware.

## F-052 addendum (2026-12-07 17:30): EcoFlow power off yes, factory reset no
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (17:30).
1. The EcoFlow app adds **power off** as a Home Assistant button, behind `allow_writes` like every control. **Factory reset is not exposed.**

## F-053 clarification (2026-12-07 17:52)
Flynn: the HA test bench (F-053.2) is not a blocker until it is built ("we can continue to deploy stuff"). Until then apps go on the Yellow after review; once the bench passes in CI it becomes the gate.

## F-054 (2026-12-07 18:16): no fake motion; Claude does dashboard work directly
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (18:16).
1. Dashboards show no fake data or fake activity: nothing may imply data that is not real (e.g. traffic pulses on network links with no measured traffic, an offline node drawn as live). Movement that represents data only follows real values (power-flow dots from watts, pulses on links with measured traffic). Purely decorative styling (glows, gentle drift, spinning rings) is fine and stays (18:19: "these were working why are you removing them?").
2. Dashboard and card tweaks (HA Lovelace cards, theme, dashboard layout) are done by Claude directly, without a separate reviewer agent. This narrows P4 (independent review per change) for dashboard/UI work only; device code that reads or writes hardware (EG4, EcoFlow, batteries, eero) keeps its independent review.
3. Workflow (18:17): Claude may tweak the live HA dashboards directly, then push the same change into the repo afterwards so nothing is lost.

## F-055 (2026-12-08 12:13): Mac app redesign scope
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (2026-12-08 11:36, 11:37, 12:13).
1. The Mac app (PORTAL) gets a full visual redesign. The current character-grid PORTAL becomes the SSH / text-only version.
2. FlynnOS does not rebuild Home Assistant or solar dashboards. Flynn watches those in HA. FlynnOS may show HA's own dashboards inside the app, ideally the way HA itself serves them.
3. The earlier asks (Space to switch sections, the keybinding limits) are lifted for this round: Claude has open design rights. The design should use the real Mac menu bar (e.g. Go → the devices FlynnOS connects to).
4. Text size of the first mockups (15 px rows, 16 px reading) is about right; slightly smaller is fine if space needs it.
Status: design round in progress; the chosen direction will be recorded as its own decision.

## F-056 (2026-12-08 14:46): PORTAL becomes a web portal served by ARCADE (replaces F-055's Mac app)
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (2026-12-08 14:36 note "FlynnOS 2.0" and 14:46).
1. PORTAL is a web portal, built for Chrome and mobile-first for the iPhone, served by ARCADE. It replaces the native Mac app of F-055, including the Mac menu bar menus and the menu bar icon. A lightweight Mac menu bar helper may come back later as an option.
2. ARCADE stays Rust as it is now (the backend). The browser side uses whatever is best for the web; the reason is recorded per R4 once chosen.
3. Claude keeps working through the Claude desktop app, MCP and SSH. The portal is for Flynn. The "Needs you" decision cards and the "what is Claude doing" views are dropped from the portal.
4. Login is always required, on the LAN too (the Tron loading screen lives there), so the portal is ready for remote use over Tailscale, heavily locked down.
5. The portal is built to be easy to change (new ticket kinds, fields, views, looks) and links out to other systems (HA, GitHub) instead of rebuilding them. HA integration both ways is to be researched.
6. The 2027 look and screens (canvas page v2) carry over. Passkeys (Face ID / Touch ID in the browser) are to be researched as the login and as the physical OK for big changes (R10, FT-74).
7. GitHub Project #4 is renamed "FlynnOS Portal". Next: deep research, a master document, then the three external AIs (Grok, Gemini, ChatGPT).

## F-057 (2026-12-08 16:26): Portal working model, round 1 of questions
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (16:26). Options and reviewer positions: everything-app `docs/research/portal/MASTER.md` §5 (v2), questions 1–5.
1. **Agent activity in the Portal:** no live feed and no review queue. A quiet "since you last looked" digest of outcomes. Decisions stay in chat with Claude. The only approval in the Portal is the iPhone physical OK for big changes. Refines F-056.3.
2. **Checkpoints and open loops:** yes. Claude writes a checkpoint at each milestone (done, decided, next, blocked) and logs every "I'll do that later" as an open loop until closed; each project shows its latest checkpoint; new sessions read them first. Before designing it, Claude personally (not an agent) researches the archived original IsoKron tools (Sextant, the orient command and card, and the single hash-chained event chain all agents oriented to as the source of truth) and how they can fill the gaps in "who knows what and what is true" on ARCADE. The findings go back to the same four reviewers to riff on.
3. **Decision register in FlynnOS:** yes. Searchable decisions with Flynn's exact words kept apart from Claude's reading, alternatives and what each supersedes; the verbatim record stays in the design repo. Expected to fit with item 2.
4. **Deep links both ways (Talk about this, Start here, Portal links in replies, iPhone Ask Claude shortcut):** conditional. Only worth it if items 2 and 3 make a fresh Claude conversation genuinely know the current state and orient without Flynn explaining. Revisit after 2 and 3 are proven.
5. **Host name:** try Claude's way first (one name on Flynn's own domain whose public DNS points at ARCADE's LAN address, plus a local answer on ARCADE for offline use); if that fails, Gemini's (tailnet name with a local DNS entry); then fall back to two names / two passkeys.

## F-058 (2026-12-08 16:49): Orientation on ARCADE, modelled on IsoKron's Sextant
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md` (16:49). Research: everything-app `docs/research/isokron-orientation/2026-12-08-isokron-orientation-review.md`.
Flynn: "If we can pull this off on Arcade, with the exact same level of detail it would change my life! … keep it as close to that to start and only improve on the design from there."
1. GRID's chain is the single authority for decisions, checkpoints, open loops, standing rules and facts. The design repo becomes a mirror or archive, not a second authority.
2. Flynn's exact words live on ARCADE (private) as the source and are mirrored to the private design repo. Backup options to be discussed (USB sticks are available).
3. The IsoKron orientation ideas are built natively into GRID in Rust wherever possible, not run as kronicle-lite / cc-anchor / sea-lite beside it.
4. The "orient" code-word and the wake contract return, carried by the FlynnOS Claude Project and by the Claude desktop app's app-level instructions (which apply to every Claude), since all work should flow through FlynnOS.
5. Start as close to the IsoKron setup as possible (rules, CLAUDE.md, skills, project instructions, memory seed, hooks, the whole set), then improve it for what exists today (current Claude app features, deep links, skills, workflows).
6. External round on this before answering Portal questions 6–18: the four reviewers get everything, personal details included (old system, current system, the workflow and this discussion).

## F-059 (2026-12-08 17:46): The Claude bridge (local MCP over a forced-command SSH key)
Flynn's words: everything-app `docs/source/2026-12-07-plugins.md`, 17:46 entry. Draft ideas: everything-app `docs/design/claude-bridge.md`.
1. Running `claude -p` workers on his own Max accounts is fine. Flynn checked with Anthropic support years ago; it is dropped as a question.
2. Narrow named tools (deploy, logs, status, backup now) are built **in addition to** the full shell, not instead of it. Once the narrow tools are proven to meet his needs, the full shell is made harder to reach. It is not removed.
3. The same bridge goes on all of his machines eventually. The server Mac waits; it becomes a FlynnOS plugin later.
4. Cloud sessions getting FlynnOS tools through the Mac: yes. Finish the remote MCP (mcp.plotnode.io, FT-60) tonight.
5. Desktop chat files jobs that bg-agent Claude Code workers do: yes, a favourite. Workers may run on either the Max accounts or API credits, switchable as he likes. Phased later in the build.

## F-060 (2026-12-08 18:23): Orientation round 1 (from the master merge, everything-app docs/research/orientation/MASTER.md)
1. **Freshness gate:** reads are always free. GRID refuses a write from a session that never oriented, oriented too long ago, or has an unacknowledged safety retraction on the items it touches. The refusal carries the briefing.
2. **Identity:** principal proven by the SSH key, plus a server-minted session per chat, plus a cursor per session. No account-wide cursor.
3. **Rules from the chain:** standing rules and instruction files become chained records served in `brief`. The text pasted into each Claude account is a short, versioned bootstrap (`wake-1`), and ARCADE flags old text. Flynn added: **standardise the format so token caching is maximised**, meaning the stable parts are byte-identical across calls and placed first.
4. **Handoffs** are first-class records (Desktop ↔ Code ↔ the next chat). GRID writes a mechanical checkpoint for a session that changed things and went quiet.
5. **Custody witnesses:**
   - signed checkpoints;
   - USB stick export;
   - a nightly `verify`;
   - an OpenTimestamps stamp (hash only);
   - checkpoint lines in the public repo.

Round 2 is held until the reviewers' replies on Skills over MCP are in.

## F-061 (2026-12-08 18:58): Orientation round 2
1. **ARCADE is the single home of every procedure:** orient, decision rounds, capture, checkpoint, work-ticket, review, power-change, runbooks.
   - Each is a chain record that goes live only when Flynn confirms it.
   - Delivery: native skills where the client supports them (Claude Code with the server added directly), a plugin for chat, a "read procedure" tool fallback everywhere, and a pinned copy for workers.
   - Runbooks (R9) use the same format.
2. **Two doors.** The SSH link stays the main door on the Mac. The remote connector (mcp.plotnode.io through Cloudflare) is a smaller, scoped second door and the only door for the web and the iPhone. Big changes through it start restricted.
3. **Closed list of record types:** Fable's thirteen (ticket, project, article, decision, rule, asset, place, person, service, device, checkpoint, open_loop, reading). A new type needs a decision record. Flynn: the flat, standard JSON structure "will help a lot".
4. **No lead-lease build.** Flynn already runs teams on separate work, and claims fence tickets. Keep only the "other live sessions and what they hold" line in `brief` (part of F-060.2).
5. Design repo as a nightly mirror written from FlynnOS: **pending**. Flynn asked for an ELI5 first.

## F-062 (2026-12-08 19:33): Orientation round 3, and F-061.5
0. (F-061.5) **FlynnOS becomes the original; the private design repo becomes its automatic nightly copy**, after the one-time import is proven. SO-1 is reworded to "capture into FlynnOS; the repo is the nightly copy". USB sticks hold a copy too.
1. **Mac Touch ID owner key** (a Secure Enclave SSH key, pinned on ARCADE to owner-OK actions). Reuse the TOWER gate's earlier working code where possible. The iPhone passkey stays the OK for big and power changes. This revives FT-74.
2. **Routes to hands-on work, in this order:** (A) a one-click link that opens a Code-tab session for a ticket; (B) a scheduled task in the Code tab; (C) the bg-agent headless loop.
3. **Merge and deploy behind ARCADE** (a merge tool checking CI green, reviewer ≠ author and PR linked): the **final stage only**, once the whole system is built and tested, for upkeep after development.
4. **GitHub status mirrored into FlynnOS permanently** (Flynn's direction: "makes orient stronger"): PRs, merges, CI runs, the queue and runners, as observed facts in `brief`, so agents needn't check GitHub and both teams see each other's merges. Sea is the single source of truth outside code and CI. Flynn's new want: **watch CI live in Home Assistant** (queue, running jobs, which runner, which code), read off ARCADE. The GitHub Projects retirement follows once the Portal shows status.
5. **Power-change approval flow:** the tool call pauses with a link to the Portal approval page and the safety case. Flynn approves with Face ID on the iPhone. The approval is a chain record bound to that exact change. A timeout is retried later. Unattended workers escalate to "waiting on Flynn".

## F-063 (2026-12-08 20:33): Portal round A (partial)
1. Front end: **open**. Flynn leans to Svelte for lightness as the Portal grows. Three Claude agents are weighing it: hands-on Svelte / React / Preact prototypes with measured numbers, and an analysis of what Svelte would give up for us.
2. Security must-list: **M1–M6 yes** (real HTTPS and one door; passkey sign-in with recovery; locked session and page rules; uploaded files kept apart; the server stamps who did it; keys never reach the browser). **M7 kept without the 7-day cool-down** (Flynn: "hell no"). Lock file, no install scripts, pinned and verified builds and a dependency budget stay. The iPhone physical OK is required before any power-equipment control (as F-062.5).
3. HA boundary: **yes overall**. Flynn sees useful overlap: assets (Kia, Honda generator, Pi 5, S.A.W.) usable in HA too, and the GitHub runner/CI status in HA (F-062.4). Claude to riff; final shape **open**.
4. Live HA facts on the Portal home: **yes**, small and tasteful, as glanceable widget tiles: Power, ARCADE, HA, Pi 5, S.A.W., media server, Portal health. Same data from HA via ARCADE (no rebuilding), either Portal-native tiles fed through ARCADE, or embedded custom HA cards. Flynn is still thinking about the exact approach: **Claude reminds him regularly until he decides**, as late as possible before it blocks. Plus a time-of-day greeting ("Good evening, Flynn. Welcome back to the Grid").
5. Notifications: **both, tested**. Smart routing: browser push on the desktop, the HA Companion app on the phone. Plus Flynn's asks:
   - **HA sidebar restructure**: not one "FlynnOS" entry, but sections such as Homestead and FlynnOS, organised by areas / locations.
   - **Research a FlynnOS Chrome extension**: a Claude agent is researching it.

## F-064 (2026-12-08 20:45): FlynnOS Chrome extension
1. **Yes, build it** (Portal build, after the Portal sign-in and token work). It is user-click only.
2. **v1 features:**
   - pin this chat (save the chat link and title to a ticket or decision);
   - capture selected text as a decision or review record (word for word; a decision still needs Flynn's OK);
   - one-click insert of the orient card or saved snippets into any chat box;
   - a side panel with the digest and power tiles;
   - capture a page, a selection, **a PDF, a photo or any file straight into the Codex** (Flynn: "an awesome feature");
   - Sea ticket status on GitHub PRs.
3. **Skip for now:** automatically collecting replies from AI sites (their terms ban it). "Send brief to all four" opens the tabs and puts the brief on the clipboard.
4. **Install:** "Load unpacked" from a folder that updates from GitHub, as long as it works.
5. **Security:**
   - the extension talks only to the Portal's address;
   - it touches a chat site only on the clicked tab;
   - it holds a short-lived scoped token (capture, file upload to the Codex, digest read);
   - passkey sign-in stays on the Portal.

## F-065 (2026-12-08 21:07–21:12): Portal round B, and the FlynnOS ↔ HA design
1. **Approvals cover agent-proposed big changes only.** Flynn's own actions (in HA or the Portal) never need one. Keeps F-049.
2. **Provenance display:**
   - a quiet "who made this" mark;
   - AI guesses shown with a dotted underline and a Confirm button;
   - one swipe stack for unconfirmed items;
   - undo by change set.
3. **"Show me" follow mode: yes, ON by default.** Flynn: "a major feature and I want it." It is look-only and never used on approval pages. Later it extends to showing on TVs, tablets and laptops (ties to FT-36, cast to screens).
4. **HA's Install button** may install the latest signed FlynnOS build on ARCADE, with rollback.
5. **Our own small pure-Rust passkey verifier** (Flynn 21:15: "lets write our own!"), built on proven Rust crypto crates (ring / RustCrypto). Scope: Flynn's passkeys, one relying party, ES256 and EdDSA. It checks the signature, challenge, origin and counter. It needs real-device fixtures, fuzzing in CI and an independent review. First an agent checks whether a maintained pure-Rust library now exists; if one does, use it. No OpenSSL (consistent with F-051.4).
6. **A page-rule (CSP) violation is crash-class in the CI UI tour** (keeps F-040). Flynn: "still yes, agreed", after hearing it adds seconds to CI and only blocks real violations.
7. **FlynnOS ↔ HA (final shape of F-063.3):**
   - one "FlynnOS" summary device in HA (needs-you, due today, overdue, next due, backup age), plus a per-asset HA device for assets with a "show in HA" switch (vehicles, generators, solar gear, computers);
   - HA's device registry *suggests* asset links and Flynn confirms by swipe; a linked asset shows live HA status and opens its HA page;
   - health both ways (HA's disk wear, backups, low batteries and updates into FlynnOS; FlynnOS health into HA for alarms);
   - events: allowlisted HA changes go onto asset timelines and can open tickets by rule; FlynnOS fires HA events when something needs Flynn;
   - HA run-time counters become maintenance meter readings;
   - places stay in sync (F-050.2);
   - no device control from FlynnOS at first;
   - one connection each way: HA WebSocket in as a non-admin user, MQTT out;
   - only an allowlist of HA values comes across; whichever side is down greys out and shows its age.

## F-066 (2026-12-08 21:20): Portal front end
1. **Svelte 5, plain Vite single-page app (no SvelteKit)**, in runes mode, with `svelte-check`, eslint-plugin-svelte and a pinned style guide/skill for agents. Measured on the same screen (docs/research/portal/9-frontend-measured.md): about 18 KB first load vs 67 KB for React; clean under strict CSP; fewest lines of code.
2. **Gate:** the first Portal stage's iPhone trial (bottom sheet, drag and drop, accessibility pieces, strict CSP). If it fails, switch to React 19 + Vite before other work.
3. **Why light matters (Flynn):** the Portal must also run well on low-powered devices: Raspberry Pis, and his Chromebook Slate (8 GB RAM total; modded to run Fedora Workstation / GNOME, dual-booted with ChromeOS via MrChromebox's scripts). "A light fast website that looks amazing."
4. **R4 reason (proposed wording, an agent suggestion until Flynn confirms; FT-250):** "Rust stays the authority for data, rules, search and file parsing. The browser uses Svelte because it is the lightest way to a polished interface that runs well on low-powered devices (F-066)." The same text is in `web/README.md` under "Why Svelte (R4, F-066)".

## F-067 (2026-12-08 21:56): Portal build doc, final points
1. **HA's Install button** reaches ARCADE as one narrow MQTT command: one topic, one fixed payload. The updater re-verifies the signed build anyway. This is the only inbound MQTT command and refines F-065.7's "MQTT out".
2. **ntfy is dropped.** Browser push on the desktop plus the HA Companion app on the iPhone replace it (supersedes F-046.5's ntfy mention).
3. **A fresh Portal passkey check (Face ID / Touch ID) counts as owner proof** for owner-only actions (F-032.2), alongside the Mac Touch ID owner key (F-062.1).
4. **Portal look tweaks** (colours, spacing, fonts, styling only) are done by Claude directly with no separate reviewer, like the HA dashboards (F-054). Behaviour changes keep P4's independent review.
5. **Chromebook Slate browser: Chrome** (Fedora side too). CI tests Chromium/Chrome plus iPhone Safari; no Firefox run for now.
6. **Inside the thirteen record types,** new ticket kinds, fields, views and looks are data edits. Only a brand-new top-level record type needs a decision record (squares F-056.5 with F-061.3).

## F-068 (2026-12-08 22:18): The wake rollout waits for Stage 3
Flynn: "Let's just do this in phase 3 when its ready, this is putting the cart before the horse man."
1. Pasting the wake-1 starter text (FT-141), the new Project instructions (FT-142), the CLAUDE.md wake block (FT-143), the memory pointer line (FT-144), "always allow" for brief (FT-146) and installing the orient plugin (FT-147, already built and pushed) all move to orientation **Stage 3**. They roll out once `brief` v2 (Stage 2) and the record types and import (Stage 3) exist.
2. Stage 1 keeps only prep: the rules draft (FT-148, done), the plugin repo and skill (built), and adding the FlynnOS door to Claude Code (FT-145).
3. The other walkthrough items wait for their own stages: FT-167 SO-1 wording (Stage 3), FT-180 read-only GitHub token (Stage 5), FT-205 keep-forever (Stage 9), FT-214 UI rig (Stage 11), FT-215 write token (Stage 12).

## F-069 (2026-12-08 22:32): Overnight run, and rule clean-up
0. **Merges:** Claude is lead engineer and PM and **always merges**, with no asking (Flynn: "YOU ALWAYS MERGE FOR ME DUDE, STOP ASKING EVERY TIME"). This includes PRs that touch CLAUDE.md wording already settled by decisions.
1. **The freshness gate ships in `warn` mode overnight.** Flynn enables `enforce` after reviewing the log.
2. **PR #266 (decisions F-045..F-068 + CLAUDE.md rewording): merge.**
3. **Pre-reset rules:**
   - keep R7 (every bug a guard), R9 (one runbook format), P2 (ideas never die), P3 (anti-cheating, as agent behaviour) and P13 (ELI5 help, as GEM);
   - retire R5's tool-qa reuse and P1's requirement-ID CI;
   - keep R11 for later.
4. **Flynn's "yes" in chat is the approval.** Remove the GitHub CODEOWNERS approval requirement (F-032.5). Overnight, Claude is fully authorised in advance for all build, merge, release, CI and deploy actions under the orientation build doc.
5. **The private-data report goes to Sea, not the design repo.** F-037.5's interim clause ("Claude manages agents' Sea tickets until the internet MCP is live") has expired.
6. **SO-1 new wording approved** (FT-167; live once the Stage 3 import is proven): "Everything Flynn says about FlynnOS is captured into FlynnOS: his exact words as owner-word records, decisions as decision records, work as Sea tickets. The private design repo is FlynnOS's automatic nightly copy."
7. **Most important directive:** keep the build going all night, so Flynn comes back to an orientation build as close to 100% built and ready to use as possible.

## F-070 (2026-12-08 23:12): Standing approval for FlynnOS to reach the home network; gate stays on warn

1. **FlynnOS services may reach the home network for in-spec features, and this is a standing approval ("forever").** Claude may open a FlynnOS service's network sandbox to the home LAN (and do other actions in the same lane) when an approved feature needs it, for example the Up checker (F-046) reaching Home Assistant and the other home devices. Everything outside the home LAN stays denied. The exact addresses live only in ARCADE's local config, never in this repo.
2. **The freshness gate stays in `warn` until at least 10:00 on 2026-12-09 (Phoenix).** Switching to `enforce` is still Flynn's switch (Stage 2 spec).
