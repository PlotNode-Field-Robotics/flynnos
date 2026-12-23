# FlynnOS tickets: design (v0, living document)

Status: **built (stage 1), living document.** The ticket system is in use (it is called Sea of Possibilities, "Sea", F-037): `flynnos-items`, `-links`, `-tickets`, `-assets`, `-blobs`, `-mcp`, the tickets view in PORTAL and the MCP surface are on main. The build spec is `tickets-spec.md`; this document is the original wants and principles, and §7 below records the conventions for using Sea. Flynn approved the mockup and the tickets view (F-020 to F-022). Still ahead for tickets: saved views (WP-11), `resources/read` for blob links (pending #222) and the Projects link (WP-6).

Sources:
- Flynn's words: everything-app `docs/source/2026-12-05-tickets-1.md` (batch 1).
- Research for this draft:
  - `docs/research/tickets-repos.md` (sea-lite, MWS 0.9, S.A.W. Phase A/B);
  - `docs/research/tickets-mcp-web.md` (MCP 2026-07-28, Claude rendering, rmcp);
  - `docs/research/tickets-drivers-seat.md` (Claude's walk-through).
- The broad research round, on other ticket systems, design theory and papers, comes later, once enough wants are gathered.

## 1. Principles (from batch 1)

1. **AI first.** Claude does about 99% of the ticket work. The MCP interface is the main product; the human web view (stage 2) is a second window on the same data.
2. **First-rate MCP:**
   - MWS (isokron.ai/mws, 0.9) write-safety requirements;
   - the newest MCP spec (2026-07-28);
   - hardware rules only where a ticket action drives hardware (stage 7+), under the hardware standard named in open question Q1.
3. **Build on S.A.W.'s work** by copying its patterns (Apache-2.0 with credit), not by depending on its crates. They are unpublished and tied to its bench.
4. **Atomic, batched, previewed.** One request can create a whole epic with children, fields, tags and links. "What happens if I do this?" is answered before anything changes.
5. **Takes full advantage of frontier models.** Charts, graphs, images, PDFs and maps, each where it helps.
6. **Smart, token-efficient, fast.**
7. **Many agents at once:** several Claude agents, the Smoke bots, Grok and Flynn.

## 2. The MCP layer (generic; does not depend on ticket fields)

This part can be built now. The ticket model (section 4) plugs into it.

### 2.1 Protocol and stack
- **Spec:** MCP 2026-07-28. Stateless, with `server/discover` and no session. Any state that spans calls lives in handles the server mints (`pl-N` plans, `cl-N` claims, `cur-N` cursors).
- **SDK:** Rust with official **rmcp** 3.x (Tier 1), default `chrono` feature off.
- **Transports:** stdio for local agents, Streamable HTTP for remote use and the web view.
- **Storage:** every write is a DISC ledger entry; reads come from projections that TRAIL rebuilds.
- **Mac and ARCADE:** both arm64, macOS versus Linux. The OS-specific parts (service start, paths) sit behind one small platform module. CI tests Linux; the Mac side is tested by hand with `scripts/mac-tests.sh` (FT-1693).

### 2.2 The loop: orient, read, plan, commit, wait
| Step | Tool (draft name) | What it does |
|---|---|---|
| Orient | `brief` | What changed since this agent's last marker, what is in progress and who holds it, what is blocked, what is waiting on Flynn, and the suggested next work. Returns handles, not bodies. |
| Read | `find`, `get` | Query plus text search, with compact rows, counts and cursors; field selection; `view=work/summary/full/history`; multi-get. Every read returns version tokens. |
| Plan | `plan` | A whole batch of operations, previewed with no change made. See 2.3. |
| Commit | `apply` | Commits a plan id, all or nothing. |
| Coordinate | `claim`, `release` | Leases that expire unless renewed, with a generation number so a stale worker can't write. |
| Talk | `comment`, `ask` | Append-only notes; questions to Flynn with choices and a recommendation, his answer recorded verbatim. |
| Show | `show` | Visuals (section 3). |
| Recover | `history`, `undo` | A time-boxed undo token from every write receipt. |

The core profile is these ~10 tools. Usage examples go in the tool definitions, and a skill file ships with the server (MCP skills extension). More tools only behind tool search.

### 2.3 Plans: "what happens if I do this?"
- **Input:** an ordered list of operations (create, update, move, link, close and so on). Items made in the batch get handles (`$e1`, `$c3`), and templates repeat an item per value (sea-lite `for_each`). Limits start where sea-lite's do (50 items, 100 links) and are tuned later.
- **Output:**
  - Exactly what would change, item by item, plus the knock-on effects of moves and closes: children, dependants, ordering.
  - Every problem at once, one entry per problem with its location.
  - Warnings that don't block: likely duplicates with a score, missing acceptance checks.
  - A rendered preview on request: tree, dependency graph, critical path.
  - **The output includes** `pl-N`, a single-use plan id bound to the agent, the batch digest and the versions read. It expires after a short time and comes with the exact `apply` call. A refused batch gets no plan id.
- **`apply(pl-N, idempotency_key)`:**
  - All or nothing.
  - If anything the plan read has changed since, it is refused with the current state as JSON and a fresh `plan` ready to run. Never a silent overwrite.

### 2.4 Write safety: the MWS checklist the server must pass
1. Patch semantics only. Whole-object replace needs `expected_version` plus a full read.
2. Every read returns a version. Every update, delete or move takes one, and a stale write is refused with a `conflict` error. The error carries the current state as JSON, who changed it, and the read to run. Quoted or JSON state took overwrites of the other writer's change from 38/48 runs to 0/48 in Flynn's own research.
3. No force or overwrite flag on by default.
4. Batches are all or nothing in one ledger transaction. A refusal lists each problem with its location.
5. `idempotency_key` on every write, bound to a canonical request hash.
   - A replay returns the first receipt.
   - Reusing a key with a different request is refused.
   - A lookup by key exists.
   - (MCP 2026-07-28 removed stream resumption, so client retries are normal.)
6. Strict input: no extra properties, no coercion, typed argument errors that say how to fix the call.
7. Empty or match-everything filters on bulk changes are refused unless made explicit. Bulk changes always go plan, then apply.
8. Every write result is MWS `write-result/0.1` in `structuredContent`, with a full text mirror. It points at the DISC ledger entry. Creates return their IDs even when something fails; `unknown` is used honestly.
9. Honest tool annotations. A read-only mode blocks all writes. Configuration fails closed.
10. No secrets in results. Claim tokens are shown once, at claim time.
11. Byte and token budgets on every read. A cut result says `truncated` and names the argument that narrows it. On request the server gives a cost hint ("this is ~8k tokens; `view=summary` is ~600").
12. CI on free runners: MWS `writecheck` against our server, the mcp-check grade, and the official MCP conformance suite.

### 2.5 Many agents
- Every writer has an identity (Claude main, Claude build-N, Smoke bots, Grok, Flynn) and a session label. Every change records both.
- Claims are leases with expiry, renewal and a generation fence. File-path claims are optional, as in sea-lite.
- Safe merges succeed without conflict: different tags, different comments.
- Change feed: the MCP Events extension (SEP-3415) or `subscriptions/listen`, so agents follow "anything under epic X" without polling.
- Plans are bound to the agent that made them; one agent can't commit another's plan.

## 3. Visuals
Rendering in Claude, as found today:
- MCP Apps (interactive HTML) work in claude.ai, Desktop, iOS and Cowork.
- Claude Code shows text, markdown and Mermaid, and gives images to the model.

So `show` returns an MCP App where it can render, and a PNG or Mermaid fallback elsewhere. The data underneath is the same.

First set:
- roadmap by stage;
- dependency graph with the critical path and blocked items;
- burn-up per stage (counts, no time estimates);
- board with a swimlane per agent;
- map for place-tied tickets (later stages);
- inline images and PDFs.

## 4. The ticket model
Source: batch 2 (everything-app `docs/source/2026-12-05-tickets-2.md`). Still being gathered.

### 4.1 Scope: Flynn's whole life
- One system for everything, from "change the oil in the Kia" to "update firmware on solar charge controller #2" to "write a new plugin for feature X on FlynnOS".
- It must handle messy, mixed, personal and technical work in one place.

### 4.2 Minimum fields (Flynn's list)
| Field | Notes (draft) |
|---|---|
| Ticket number | Short readable ID (`FT-21`), never reused. |
| Subject | One-line summary. |
| Date | Created at. |
| Last edited | Date and time, set by the server. |
| Status | Closed list, checked by the server. |
| Due date | Optional, with time and time zone. |
| Kind | Closed list, extendable, e.g. chore, maintenance, build, bug, idea, question, decision. |
| Category | One value from a dropdown (closed list Flynn can extend); final shape after the research. |
| Project link | Link to a project. |
| Epic link | Link to an epic. |
| Relates to | Typed links to other tickets and to items in other plugins. |
| What sparked it | Origin: a message, a reading or alert, a meeting, another ticket, Flynn's words. |
| Body | Long text (markdown). |
| Comments | Append-only thread. |
| Tags | Many per ticket. |

### 4.3 Filtering and grouping
- Any field can be a filter, sort or group key: tags, kinds, epics, projects, categories, status, dates, links, who holds it.
- Saved views, usable by both Claude and the web view.

### 4.4 Attachments
- Files can be attached: mostly PDFs, pictures, and archives (zip, tarball), and others.
- Stored once, by content hash, in the store for big files (stage 3), and referenced from the ticket.
- `get` returns small previews and handles, not the bytes, unless asked.

### 4.5 Links across FlynnOS
- Tickets link to and from items in the other plugins: lists, calendar, reminders, notes, and anything in the knowledge store (documents, files, articles).
- Links work both ways and are typed, using one link model shared by every plugin. That puts the link graph in the core, not inside tickets.

### 4.6 Assets (draft for discussion)
An asset is a first-class FlynnOS item for a physical or digital thing Flynn owns or runs. It lives in the core, not inside tickets, so every plugin can link to it.

**Identity**
- An ID that is never reused (`AS-7`), plus an optional short handle (`kia`, `cc2`, `arcade`).
- A type from a closed list that can be extended: vehicle, solar/power, appliance, computer, network, phone/tablet, tool, home system (HVAC, water), property/room, software/account.
- External IDs, so connectors can match it: the Home Assistant device id, the Victron/Solar Assistant device, the S.A.W. instrument, the MAC address, the VIN.

**Where it sits**
- `part_of`: assets nest. House > Garage > Solar system > Charge controller #2. Kia > Engine.
- `location`: chosen from a list of places (rooms and areas: Kitchen, Garage, Shed, Vehicle). Places are a simple shared list, not full assets; each can have a parent place (House > Kitchen). Moving an asset records the move with a time, so its location history is kept.
- Location can also come from radio (F-010): ESP32/LoRa/Meshtastic position reports, BLE presence near a receiver, and sub-GHz sensor decoders. These arrive as location readings with their source, signal strength and time; a confirmed manual move still wins until a newer reading disagrees by a set margin.
- Network facts (IP address, MAC, hostname) are readings, not fixed fields, since they change; connectors keep them current.

**Details**
- Make, model, serial, purchase date, price, warranty end, and notes.
- Serials, VINs and similar stay on the box, never on GitHub.
- The kind of asset decides its extra fields, the same way the kind of ticket does. A vehicle has a plate and a tire size; a charge controller has a firmware version and a battery profile.

**Meters**
- Named readings over time: odometer (miles), engine hours, battery cycles, firmware version, and so on.
- Each reading records its value, unit, time and source: entered by hand, from Home Assistant, from S.A.W., from Victron, or from a photo of the dash.
- Readings are append-only, so the history is never lost.

**What links to it**
- Tickets point at it with an `about` link. The asset page becomes its full service log: every oil change, firmware update and repair, in order.
- Recurring series attach to it ("oil change every 5,000 mi or 6 months"), triggered by its meters.
- Knowledge store items: manuals, datasheets, receipts, wiring photos.
- Lists, calendar events and notes link to it like anything else.

**Lifecycle**
- in service, stored, broken, retired, sold.
- Retired assets keep their history.

**How far to take it**
- Make something an asset when at least one of these is true:
  1. it gets maintained or serviced;
  2. it has a reading worth tracking;
  3. it has a warranty, manual or receipt worth finding again;
  4. tickets are about it more than once.
- Everything else stays a tag or plain text.
- Claude suggests making an asset when tickets keep naming the same thing. It never creates one silently.
- Import from what's already known: Home Assistant's device registry, the Eero client list, Victron/Solar Assistant (stage 6). These come in as "unconfirmed"; Flynn confirms or ignores each one, in bulk.
- FlynnOS's own hardware (ARCADE, the CM4s, the PiKVM, the Yellow) is tracked as assets from day one.

## 5. Standards we must build against
- **MWS (MCP Write Safety, isokron.ai/mws), 0.9 or newer.** Applies to every write; see 2.4.
- **MCP 2026-07-28, the newest spec.** Applies to everything.
- **HWS, Hardware Write Safety 0.1.** Flynn's standard, in the S.A.W. repo (`standards/hws/0.1`). Required for any ticket action that drives hardware.
- **Anthropic's Model Hardware Standard (MHS).** A research preview, with no public spec or SDK yet. Required where FlynnOS exposes hardware to a model once MHS is published; check its status when the first hardware-driving feature starts (stage 7).

## 6. One MCP engine, shared with S.A.W.
FlynnOS and S.A.W. use one write-safety MCP engine, not two. The engine covers:
- plan and commit;
- idempotency keys;
- the write journal;
- version tokens;
- the write-result shape.

S.A.W. Phase B already has most of it (`sawbones-mvp-host` plan and journal, `sawbones-mcp`). The ask to the S.A.W. team: split the generic parts into a crate that doesn't depend on the bench. FlynnOS depends on it as a git dependency pinned to a commit. FlynnOS's own code is the item store over DISC and the ticket model.

## Human view (approved)
Designed and approved in F-020 to F-022. Screens: `docs/design/mockups/tickets-view-r1/`. Rules: `tickets-spec.md` §11 (lanes, moves per kind, the seen marker, capture, bulk). Every edit goes through TRON (preview when there are knock-on effects, receipt, undo). Attachments open in the shared viewer (`viewer.md`).

## MCP tool surface (F-023)
Few general tools. Always loaded: `brief`, `find`, `get`, `plan`, `apply`. Plugins add operation types and registries (`get @system`, `find` over logs), never new tools. Budget measured in tokens and checked in CI. Research: `docs/research/tool-budget/`.

## 7. Sea of Possibilities: how we use it (F-037, F-038)

**What Sea is.** The name of this ticket system on ARCADE (`FT-n` tickets, `get @categories`, and so on). All tickets go in Sea, the FlynnOS build included. GitHub stays the code tracker: Sea holds the plan, reasons, status and design, not code.

**PR number on done (F-037 #4).** When a code ticket is moved to done, a comment on it names the PR number that did the work. Code and software tickets only, not life tickets. It answers "which ticket caused this change?" later. This is a convention, not enforced by a rule yet.

**Who writes what.** Claude manages other agents' Sea tickets and keeps them current as they report back, until the internet MCP is live (F-030). Every write shows under its own name (`claude`, an agent's name); `flynn` is only Flynn's own writes through PORTAL (F-032), and the owner role is only through an owner proof.

**Areas, tags and keywords (F-038).**
- **Area** is the one category on a ticket, two levels (`area` or `area.sub`). The six top-level areas are `flynnos`, `saw`, `solar`, `home`, `vehicles` and `life`, created by the owner (`TK-010`); Claude adds sub-areas (for example `flynnos.qa`) when a group of tickets needs one.
- **Tags** are free slugs for the cross-cutting detail (a part, a device, a stage, a person-visible theme), at least two per ticket; `plan` warns `similar_tag` on near-duplicates.
- **Keywords** are not a separate field: they are tags. When a thing is a real, maintained thing (a vehicle, a charge controller) it is an **asset** linked by `about`, not a tag.
- **Each ticket** also has a priority (`none|low|normal|high|urgent`, tickets-spec §4.1), a parent epic where it fits, and a body that says why it exists.
- **Pilot, then retune.** Claude pilots this and backfills existing tickets; the rules are retuned from that data before other agents use Sea through the internet MCP, and warnings for missing detail come after that.

**Refusals and imports (F-036).**
- A maintenance ticket must be `about` an asset: `TK-003` is a refusal now that assets exist (#216). Older tickets without one never block an unrelated edit.
- An imported asset can be marked `ignore` with a reason (for example a guest's phone on the network); the reason is required unless the owner does it (rule `AS-006`, and the closed loophole of a blank reason; tickets-spec §5.4).
- Attachments: a ticket row carries a `flynn://blob/sha256:` link; reading its bytes through MCP `resources/read` is pending #222. Previews come from the jailed preview worker (#217, merged; `viewer.md`; its own-user layer is #223).

**Live view and logs.** The native Mac app that showed the tickets view and the logs tail on real ARCADE data (#191, #200) was removed (F-056); the web Portal shows them now.
