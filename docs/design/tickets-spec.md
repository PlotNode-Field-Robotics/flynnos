# FlynnOS tickets: build spec (v1)

Status: **built (stage 1)** on main: WP-1 to WP-5, WP-8a, WP-8b (the jailed preview worker, #217) and the tickets view T-1 to T-5 (WP-6 is built as the `flynnos-projects` plugin, see below; WP-7b recurrence wiring, WP-11 saved views and WP-12 (the shared engine's `plan`/`invoke_safe`) are not built). It began as the **buildable spec** for issue #31. It turns `tickets.md` (all sections) and decisions F-004 to F-011 (with F-020/F-021 for the tickets view, §11; items new in round 2 are marked "F-021") into crate boundaries, exact fields, the MCP contract and work packages that agents can build in parallel. Where this spec picks something the decisions left open, it says so in §9 and gives a recommendation; those points are the only ones that need the owner.

Sea conventions (areas, tags, PR number on done, who writes what): `tickets.md` §7. Owner-only ops use an owner proof, interim by local root until K-6 (#70): `owner-local-root.md`.

Inputs: `docs/design/tickets.md`, `docs/decisions.md`, `docs/research/*.md`, the code on `main` (`flynnos-items`, `flynnos-mcp`, `disc`, `trail`) and the shared engine traits in `mws-engine` (S.A.W. #545, used by open PR #30).

Notation: `T?` optional, `T[]` list, `A|B` closed choice, `≤n` max length or count. All JSON is compact (no indentation) on the wire.

---

## 1. Crates and the dependency graph

```
disc, disc-sha256, disc-store-file, trail          (ledger, unchanged)
        │
flynnos-items      generic item store: ids, kinds, fields, parent, plan, claims, comments,
        │          query engine, saved views, plugin registry      (WP-1, WP-9)
flynnos-links      one typed link graph for every plugin            (WP-2)
   ┌────┼──────────────┬───────────────┬──────────────┐
flynnos-tickets   flynnos-assets   flynnos-projects   flynnos-blobs
 (WP-4)            (WP-5)           (stub, WP-6)       (WP-3, WP-8)
   └────┬──────────────┘
flynnos-recur      series, triggers, next-copy spawning             (WP-7)
        │
flynnos-mws        bridge to mws-engine (PR #30)                    (WP-12)
flynnos-mcp        tools, results, budgets, transports              (WP-10, WP-11)
```

| Crate | Owns | Deps beyond std + workspace crates |
|---|---|---|
| `flynnos-items` | store, plan/effects, claims, comments, numbering per id prefix, plugin `Registry`, query engine (moved out of `flynnos-mcp/src/reads.rs`), saved views (`VW-n`) | `serde`, `serde_json` (as today) |
| `flynnos-links` | link types, ref namespaces, link storage, backlink index, cycle and cardinality checks, dangling report | same |
| `flynnos-tickets` | ticket kinds, statuses, fields, categories, tags, computed fields | same |
| `flynnos-assets` | assets, places, meters, readings, location history, import review | same |
| `flynnos-projects` | the project item (`PJ-n`), minimal now; the Projects plugin grows it (F-006, F-009) | same |
| `flynnos-blobs` | content-addressed store, blob records, refcount, cleanup; previews in a separate worker binary | store: `disc-sha256` only; worker: see WP-8b |
| `flynnos-recur` | series rules and evaluation | `jiff` (time zones, RFC 9557; MIT/Unlicense), needs a `deny.toml` entry |
| `flynnos-mcp` | the MCP surface only: no domain rules | as today |

Rules:
- **Plugins are kinds plus namespaces.** A plugin registers with `Registry::add(plugin)`: its `KindSpec`s (with id prefix), op handlers, link rules, computed fields and brief sections. The current single `Schema` trait becomes one entry in the registry; `TestSchema` stays for tests.
- **One store.** Every plugin item lives in the one item store and one DISC ledger, so a plan can touch tickets, assets and links in one all-or-nothing batch.
- **Later plugins** (lists `LI-n`, calendar `EV-n`, reminders `RM-n`, notes `NO-n`, knowledge store `KS-n`) join by registering kinds and a namespace. Until a namespace is registered, a link to it is refused with `not_supported`. Two namespaces are external and need no plugin: `url:` and `gh:owner/repo#n`; they are stored as given and marked `unverified`.
- **Projects owns the project.** Tickets only link to it (`in_project`). `flynnos-projects` ships only `subject`, `status` (`active|paused|done|dropped`) and `body`, so tickets can link now; the Projects plugin extends the kind later through TRAIL upcasters, never a second project type.

## 2. Shared pieces in `flynnos-items` (WP-1)

**Ids.** One counter per prefix, dense, never reused: `FT-n` tickets (all kinds share it), `AS-n` assets, `PL-n` places, `RS-n` series, `PJ-n` projects, `VW-n` views, `LK-n` links, `RD-n` readings. The internal `u64` stays; the store keeps `(prefix, n) ↔ u64`. Comments are `FT-21#c3`. Blobs are `blob:sha256:<hex>`. Registries are read as pseudo-ids: `@kinds`, `@categories`, `@tags`, `@views`, `@places`, `@link_types`, `@meters`.

**New field types** (strict, no coercion), added to `FieldType`:

| Type | Wire form |
|---|---|
| `Markdown{max}` | string |
| `Slug` / `SlugList{max_items}` | `[a-z0-9][a-z0-9-]{0,39}` |
| `When` | `"2026-12-08"` (an all-day date in the home time zone, F-013) or `"2026-12-08T09:00-05:00[America/New_York]"` (RFC 9557; for a date-time the offset is required, the zone name optional) |
| `Money` | `{"amount":"42.50","currency":"USD"}`: canonical decimal string (no leading zeros, `-` allowed, never `-0`) with exactly the currency's ISO 4217 decimals (JPY 0, most 2, KWD 3) |
| `Checklist{max_items}` | `[{"text":"≤200","done":false}]` |
| `Ref{namespaces}` | `"AS-7"`, `"PL-3"`, `"PJ-2"` |
| `Object{fields}` | nested strict map |
| `Sensitive<T>` | any of the above, flagged: never in logs, the text mirror and structured content show `"•••"` (always, until an owner-only full view exists), excluded from `show` exports; cannot be filtered or text-searched (`not_permitted`); a kind change that would move one into `extra` is refused |

**Kind change.** `update` may set `kind`. Fields the new kind lacks move to `extra` (an object visible in `view=full`); status maps to the new kind's first status in the same group. The preview lists both.

**Merge-safe ops.** `tag`, `untag`, `link`, `attach`, `comment`, `record_meter`, `record_location` take no version and never conflict.

**Per-field conflicts (F-021 #3).** A stale `expected_version` on any other op is **re-planned automatically** on the current head when the changes since that version don't touch the fields the op wants; it is refused as `conflict` only on a real overlap. It uses the existing lists in `Conflict`:
- `changed` = the union of the fields written by every record after the op's version (link records count as `link:<type>`, a kind change counts as every field);
- `wanted` = the fields the op reads or writes: `update` its `set`/`unset` keys (setting `kind` wants every field); `close`/`reopen` `status`, `resolution`, `waiting_on`; `move` `parent`; `answer` `answer`, `status`; `assess`/`confirm`/`ignore` `review`, `confirm`; `void` every field.
- `changed ∩ wanted = ∅` → the op is re-validated on the head, CLU runs again, and the preview and the result carry `replanned:[{id, from:"v:3", to:"v:5", others_changed:["planned"]}]`. Otherwise `conflict` with the overlap fields, their current values and who wrote them; the UI shows the side-by-side view (§11.6). Fields are compared whole: there is no text merge inside `body`.
- The same rule runs at `apply` under the writer lock. If the re-planned effects (knock-ons) differ from the ones previewed, `apply` is refused `conflict` with the fresh plan, so nobody applies a preview they didn't see.

**Reasons and owner-set fields (F-021, F-015 #5).** Every write op takes `reason?` (Text ≤300). The projection keeps, per item and field, the **last setter** (`owner` or the agent actor), rebuilt the same on replay from the role TRON writes into each record. An agent op that changes or unsets a field whose last setter is the owner must carry a `reason`; without one CLU rule `KR-001` refuses it `not_permitted` at the step (`fix: "add a reason"`). The reason is stored on the write's record and shown in `history` (`reason` column), in the "since you last looked" marker (§11.4) and in the history pane. Owner writes may carry one; it is never required.

**Bulk targets.** Every op that takes `id` also takes either `targets: {"FT-12":"v:3","FT-13":"v:5"}` or `where: <find query>`. `where` with an empty or match-all filter needs `"all":true`; more than 200 matches is refused `too_many`. Plan resolves `where` to concrete ids and the versions read, and lists them in the preview; apply then checks those versions as usual.

## 3. Links (`flynnos-links`, WP-2)

A link is stored **once**, as its own record: `LK-n {from, type, to, note? ≤500, anchor?, meta?, by, at, removed?}`. Wording in both directions comes from the type. The backlink index (`to → [LK]`) is a TRAIL projection, never a second write. Adding or removing a link does not bump either endpoint's version; `unlink` names the `LK-n` (links are immutable, so the id is the version).

**Links never conflict with each other.** A link batch is refused under the lock only when the very link it asks for (same ends and type) is live by then; the caller then prepares again and sees "no change" with no inverse. Any other link made meanwhile takes an earlier number, and the store numbers this record itself. The `LK-n` a plan shows is what it expects, not a promise: the journal reports the numbers actually minted (in the commit result, and in the stored receipt's `link_made` and step summaries), and those are the final ones. A link's undo removes the record this batch made by its ends, never by a number picked at plan time, and it carries the expected number as a floor plus the writer (`by`, `session`) of the link: if the live link between those ends was made by someone else, or is numbered below the floor, the undo is a `conflict` and nothing is written. A link to an outside end (`url:`, `gh:`, `blob:`) has no ends to name, so its undo names the number, which the journal keeps exact for it. `unlink` by `LK-n` cannot remove another writer's link. An unlink of a link that is already gone is a `conflict` at plan and at commit (`not_found` only for a number that never was a link). An undone unlink comes back as a **new** `LK-n`: numbers are never reused, so the restored link is not the old record.

| Type | Outward / inward | Ends (from → to) | Rules |
|---|---|---|---|
| `parent` | parent of / child of | ticket → ticket; asset → asset (shown contains / part of); place → place | set by `create.parent` or `move` only (`link type=parent` is refused with that fix); one parent; acyclic; idea cannot be a parent |
| `blocks` | blocks / blocked by | ticket → ticket | acyclic (batch edges included); feeds `ready` |
| `relates` | relates to | any → any | symmetric, stored once with `from < to` |
| `duplicates` | duplicates / duplicated by | ticket → ticket | closing with `resolution=duplicate` requires one |
| `fixes` | fixes / fixed by | ticket → ticket | a plain relation: closing the fix closes nothing by itself |
| `supersedes` | supersedes / superseded by | same kind family | none |
| `sparked` | sparked / sparked by | any → ticket | a ticket's `sparked_by` is the inward side |
| `references` | references / referenced by | any → `KS`, `url:`, `gh:`, blob, any | `anchor` allowed |
| `about` | is about / subject of | ticket, series → asset, place | maintenance requires ≥1 to an asset |
| `in_project` | in project / holds | ticket → `PJ` | ≤1 per ticket; a child created under a parent with a project inherits it (shown in preview) |
| `instance_of` | instance of / has instances | ticket → series | server-written only |
| `scheduled_as` | scheduled as / schedules | ticket → `EV`, `RM` | waits for calendar plugin |
| `attachment` | has attachment / attached to | any → blob | `meta {filename ≤255, caption? ≤500}` |

`anchor` (from W3C Web Annotation): `{"page":212}` or `{"quote":"torque spec","prefix?":"…","suffix?":"…"}`.

**Soft delete.** `void` hides an item; its links stay stored, are hidden from normal reads, and each one is listed in `brief.dangling` until someone unlinks it or reopens the item. Nothing is ever erased; the one exception is the bytes of a file Flynn has forgotten (`forget_file`, §6).

**Registry API.** `LinkRule {type, from: Namespaces, to: Namespaces, max_out?, max_in?, acyclic, requires?}`; `Namespace {prefix, plugin, resolve(&ref) -> Exists|Voided|Missing, title(&ref)}`.

**As built (WP-2, PR for #47).**
- `flynnos-links` is a leaf crate (std, `serde`, `serde_json`): refs and namespaces, the rules table, `LinkIndex` (records plus the derived backlink index) and the checks. `flynnos-items` depends on it, not the other way round, because the one TRAIL projection (`View`) has to fold link events. Items calls the checks from the planner and from the commit path it already has; there is no second writer.
- Ledger: link records are kinds 19 (added) and 20 (removed) at payload version 2, each on its own `LK-n` stream, so a link bumps neither end's version. They appear in the source item's `history` at the version it was at. Version 1 records (on the source item's stream, far end by number) are upcast, and a link written inline on an old `Created` record is folded into a record; both are numbered `LK-n` in ledger order, and keep counting as the source item's versions on replay.
- The checks are pure functions over a link view (closures) and a batch of `Change`s: `check_type`, `check_shape`, `check_cycles`, `check_cardinality`. Cycles and cardinality judge the net graph (live links, minus the batch's removals, plus its adds) and report every add that lies on a loop at its own location.
- `unlink` takes `{"link":"LK-4"}` (no version) or the old `{id, expected_version, type, to}` form. `link` takes `note`, `anchor`, `meta` and a far end of `url:`, `gh:owner/repo#n` or `blob:sha256:<hex>`; `url:`/`gh:` are stored as given and marked `unverified`, `blob:` and any unregistered prefix are `not_supported` until their plugin registers.
- `instance_of` is refused for the `link` op (`not_permitted`): its writer (WP-7b) is the server. The `requires` column is carried in the table but enforced by the plugin's rule pack (WP-4, K-2).


## 4. Tickets (`flynnos-tickets`, WP-4)

### 4.1 Base fields (every kind)

| Field | Type | Set by | Notes |
|---|---|---|---|
| `id` | `FT-n` | server | never reused |
| `subject` | Text ≤80, required | caller | no separate name (F-004 #6) |
| `kind` | enum, required | caller | §4.2 |
| `status` | enum per kind | caller | default: kind's first status |
| `category` | Ref to `@categories`, default `unsorted` | caller | §4.4 |
| `tags` | SlugList ≤20 | `tag`/`untag` or create | §4.4 |
| `priority` | `none|low|normal|high|urgent`, default `none` | caller | |
| `body` | Markdown ≤64 KiB (idea ≤4 KiB) | caller | |
| `origin_note` | Text ≤500 | caller | when the spark is not an item ("heard a squeal on the drive home") |
| `start`, `planned`, `due` | When | caller | start hides from `ready` until then (F-004 #1) |
| `waiting_on` | Text ≤80 | caller | required when status group is `waiting`: `owner`, `part`, `weather`, `agent:<name>` or free text |
| `resolution` | `done|wont_do|duplicate|obsolete` | `close` | |
| `extra` | Object | server | after a kind change |
| `created`, `updated`, `closed` | timestamps | server | `updated` is "last edited" |
| `created_by`, `updated_by` | actor `{agent, session}` | server | |
| `holder` | actor | derived | from the live claim |
| `project` | derived | links | the `in_project` target |
| `epic` | derived | links | nearest ancestor of kind `epic` |
| `sparked_by` | derived | links | inward `sparked` links |
| `comments` | append-only `{no, body ≤8 KiB, by, at, reply_to?}` | `comment` | never edited |

### 4.2 Kinds, statuses and groups

Groups: `backlog`, `todo`, `active`, `waiting`, `done`, `canceled`. `close` moves to the kind's first done/canceled status (or the one named); `done` group ⇒ `resolution=done`; `canceled` ⇒ `wont_do|duplicate|obsolete`.

| Kind | Statuses (group) | Extra fields |
|---|---|---|
| `idea` | new(backlog), exploring(active), parked(waiting), promoted(done), dropped(canceled) | none (F-011 #1); can't have children |
| `task` | backlog, todo, doing(active), review(active), waiting, done, canceled | none |
| `chore` | todo, doing(active), done, skipped(canceled) | none |
| `errand` | todo, done, canceled | none |
| `maintenance` | todo, scheduled(todo), doing(active), waiting_parts(waiting), done, skipped(canceled) | `parts` TextList, `cost` Money; requires `about` → asset |
| `purchase` | wanted(backlog), researching(active), ordered(waiting), received(done), canceled | `vendor` Text ≤100, `cost` Money, `url` Text, `qty` Int 1..9999 |
| `build` | backlog, todo, doing(active), review(active), waiting, done, canceled | `repo` Slug, `acceptance` Checklist ≤30, `prs` TextList ≤20 |
| `bug` | new(backlog), confirmed(todo), fixing(active), review(active), waiting, fixed(done), wont_fix(canceled) | `severity` low/normal/high/critical, `repro` Markdown ≤8 KiB, `repo` Slug |
| `question` | open(todo), asked(waiting), answered(done), dropped(canceled) | `choices` TextList ≤8, `recommendation` Text ≤500, `answer` Text ≤8 KiB (owner only, verbatim) |
| `decision` | proposed(todo), discussing(active), decided(done), rejected(canceled) | `options` TextList ≤8, `outcome` Text ≤2000 |
| `epic` | backlog, todo, active, done, canceled | `goal` Text ≤500, `acceptance` Checklist ≤30 |

Promoting an idea is a kind change in place (`update kind=build`), so the FT number and links survive; or create + `sparked` link + close as `promoted`. Adding a kind or status is a design change (owner).

### 4.3 Computed fields (never stored)

- `group`: the status group.
- `ready`: group `todo`, no open `blocks` inward, `start` passed or absent, no live claim by someone else.
- `overdue`: `due` < now and group not done/canceled; or the series meter point passed (§5.2).
- `due_soon`: within the warn window (default 3 days; series may set its own, in days or meter units).
- `urgency` (Taskwarrior-style, weights in config): overdue, priority, blocking others, blocked (negative), active, age and idea (negative). The numbers are `Weights::default()` in `flynnos-tickets` (`computed.rs`); priority dominates and blocking only breaks ties within a priority (FT-888).

Every computed field can be filtered, sorted and grouped like a stored one.

### 4.4 Category and tags

**Category: one per ticket, two levels** (`area` or `area.sub`, e.g. `home`, `home.solar`, `vehicles`, `flynnos.plugins`). Why two and not a deeper tree: the specific thing (a vehicle, a charge controller) is now an **asset** linked by `about`, so a third level would duplicate assets; two levels still make a phone dropdown short (top level with grouped options) while giving the sort the research asked for. Registry `@categories`: `{code, label, parent?, archived}`; codes never change (labels can). Top-level codes are the owner's (`add_category` without parent is owner-only); agents may add second-level codes, and each addition is listed in `brief`. New tickets without one get `unsorted`, so idea capture never blocks; `brief` counts `unsorted`.

**Tags:** free slugs. `plan` warns `similar_tag` (score) when a new tag is within edit distance 2 of, or equal after dropping hyphens and a trailing `s` to, an existing tag. `merge_tags {from[], into}` retags everything in one plan.

### 4.5 As built (WP-4, PR for #48)

- `flynnos-tickets` registers with TRON (`flynnos_tickets::plugin`, `default_plugins`); `flynnos-mcp` and `flynnosd` boot with it by default. The plugin never writes.
- Kinds: the eleven of §4.2 on `FT-n`, plus a `category` record on `CAT-n` (not listed by `find` or `brief`; read it as `get @categories`). A create gets the kind's first status and category `unsorted`.
- `close` takes `status?` and lands in the kind's first done status (`resolution=done`), or the first canceled one for `wont_do|duplicate|obsolete`, or the status named; `reopen` goes back to the first todo (else backlog, else active) status. Both are one plan step (a status patch beside the close).
- CLU rules: `TK-001` status group done/canceled exactly when closed (so `update` cannot finish a ticket); `TK-002` waiting needs `waiting_on`; `TK-003` maintenance `about` an asset (enforced since the assets plugin registers `AS-n`, Flynn 2026-12-06, #216: a create, or a kind change into maintenance, needs the `about` link in the same batch; older tickets without one never block unrelated edits); F-025 (only the owner writes `answer`, by every path) is the planner's own check from #128 (`TK-004` is retired so it is enforced once); `TK-005` category is `unsorted` or a live category; `TK-006` a `duplicate` close needs a `duplicates` link; `TK-010` top-level categories are the owner's; `TK-011` `area.sub` needs a live `area`; `TK-012` codes are unique; `TK-013` codes never change; `TK-014` only the owner archives or unarchives a top-level category. `TK-015` (F-026) only the owner marks an unanswered question answered, closes it done, or changes its kind (judged on the kind before the batch, so a kind change cannot route around it); `TK-016` (F-026) a non-owner closing or voiding an unanswered question (so a cancel) needs a `reason`, including a question created in the same batch. A non-owner sets a question `asked` only through `ask` (planner check). `TK-014` also covers voiding and restoring an area. Inline comments go on listed (ticket) items only. The plugin provides `questions()`, `waiting_status()` and `todo_status()` so `ask`/`answer` (#128) work on tickets; an `asked` question needs no `waiting_on`.
- Ops: `add_category {code, label, parent?}`, `archive_category {code}` (an area takes its live `area.sub` categories with it in the same step; a live sub under an archived area is flagged `area_archived` in `@categories`), `unarchive_category {code}` (shows that one category again: an area comes back alone, its sub-categories one by one), `merge_tags {from[], into}` (a `for_each` of version-free `tag` ops; `tag` takes `untag[]` for this). `capture {subject}` is a core op: a create of the capture kind (`idea`) with only its required fields.
- Computed (never stored, filterable and shown in `find`/`get`, `order: urgency|-urgency`): `group`, `lane` (§11.1 ids `needs_flynn`, `blocked_waiting`, `ideas`, `todo`, `in_progress`, `done`), `ready` (any live claim counts, the reader is not known), `overdue`, `due_soon` (3 days), `urgency` (a due date ahead scales from +12 down to +6 at 14 days and adds nothing beyond). A bare date compares with today's home date (F-013).
- One-call capture (F-012 #1) without a new tool (F-023): `apply` takes `ops` instead of `plan_id` when every op is merge-safe (captures and creates of the capture kind with only required fields, `tag`/`untag` by id with no version), up to 200, or a list of only `comment` ops; it returns `created_ids`. `reason` is recorded on any inline op, a capture or create included (it shows in the item's history); a blank reason is refused. Captures do not count against the 50-create batch limit. Anything else is `not_supported` with "plan, then apply".
- Registries: `@kinds`, `@categories`, `@tags`. Brief sections: `needs_flynn` (questions with their choices), `overdue`, `due_soon`, `new_ideas`, `unsorted`, `categories_added` (agent-added, since the brief's marker); `next` is ranked by urgency.
- Not yet: `in_project` inheritance (WP-6), saved views (WP-11).

## 5. Assets, places, meters (`flynnos-assets`, WP-5)

### 5.1 Records

**Asset `AS-n`:** `name` Text ≤120 (required), `handle?` Slug unique, `type` (`vehicle|power|appliance|computer|network|phone|camera|generator|tool|home_system|property|software|tv|furniture|trailer|drone|battery|solar_panel|other`, extendable by design change), `tags?` SlugList ≤20, `lifecycle` (`in_service|stored|broken|retired|sold`), `make`, `model` Text ≤100, `serial` Sensitive Text, `purchase_date` When, `price` Money, `warranty_end` When, `notes` Markdown ≤16 KiB, `external_ids` Sensitive Object (`ha_device`, `victron`, `saw_instrument`, `mac`, `vin`, `eero`), `confirm` (`unconfirmed|confirmed|ignored`), `import?` `{source, external_id, seen_at}`, `review?` `{confidence 0..1, reason ≤300, by, at}`. Nesting is the `parent` link (contains / part of). Per-type fields: vehicle and trailer `plate` Sensitive, `tire_size`; vehicle `fuel`; power and battery `battery_profile`; computer and network: none (facts are readings). Derived: `location`, `meters` (latest of each), `log` (tickets `about` it, newest first).

**Place `PL-n`:** `name` ≤80, `kind` (`building|room|area|outdoor|vehicle|site`), `parent?` place, `geo?` Sensitive `{lat, lon, radius_m}`. A simple shared list, not an asset.

**Meter definition** (on the asset, set at create or by `add_meter`): `{name Slug, unit (mi|km|h|cycles|°C|%|V|kWh|text), kind counter|gauge|text}`. Network facts (`ip`, `hostname`, `mac`) and `firmware` are `text` meters.

**Reading `RD-n`** (append-only, never edited or deleted):
```
{asset:"AS-7", meter:"odometer", value:104230 | "1.4.2", unit:"mi", at:When, recorded_at:server,
 source:{type:"manual"|"ha"|"saw"|"victron"|"photo"|"radio"|"import"|"device", ref?:"…",
         receiver?:"AS-3", rssi_dbm?:-87, snr_db?:7.5, gps?:{lat,lon,acc_m}},
 by:actor, note?:≤300, blob?:"blob:sha256:…", confidence?:0..1, corrects?:"RD-n"}
```
A wrong reading is fixed by a new one with `corrects`; reads then skip the old one. A `counter` that goes down is refused by `record_meter` unless `reset:true` or `corrects` (a reading made another way still warns `meter_went_backwards`). Computed meter and location times are shown in the home zone.

### 5.2 Location history

Every location change is a **location reading** (`meter:"@location"`): `place?`, `gps?`, plus the source fields above (F-010). Manual `locate` writes one with `source.type="manual"`, `confidence=1`. Current location = the latest manual reading, **until** a newer non-manual reading disagrees with it and either has `confidence ≥ 0.8` or is the third disagreeing reading in a row within 30 minutes (both in config). The derived `location` carries `{place, since, source, confirmed:bool}`.

### 5.3 Imports and review (F-008)

Imports create assets with `confirm=unconfirmed`, hidden from default finds (`state` filter `unconfirmed`). Claude's first pass writes `assess` (confidence + reason) on each, then `confirm` those it can. The server allows a non-owner `confirm` only when its own `review.confidence ≥ auto_confirm_min` (default 0.9); otherwise `not_permitted`. The rest wait in `brief.review` for the owner, who confirms or ignores in bulk (`where` + `all`). Matching on `external_ids` makes re-imports update `import.seen_at` instead of duplicating. Claude suggests a new asset (warning `suggest_asset`) when ≥3 open tickets share a noun phrase with no `about` link; it never creates one without a plan.

### 5.4 As built (WP-5, PR for #49)

- `flynnos-assets` registers with TRON (`flynnos_assets::plugin`); `flynnos_mcp::default_plugins` boots tickets and assets together, for `flynnos-mcp` and `flynnosd`. The plugin never writes.
- Kinds: `asset` (`AS-n`, nests under assets), `place` (`PL-n`, nests under places) and `reading` (`RD-n`, append-only: `Schema::append_only`). The place field the spec calls `kind` is `type`, because `kind` is every item's own kind in reads and filters. Meter definitions are stored on the asset as `meter_defs` (a list); `meters` is the computed latest value of each. A reading's `gps` is a top-level sensitive field, not inside `source`, so it is masked like any sensitive field. `by` and `recorded_at` are the item's own `created_by` and creation time, not fields.
- New field types in `flynnos-items`: `Number {min, max}` (an integer is written as one; a fraction only between 1e-5 and 1e15 in size, so serde and RFC 8785 print the same text), `List {item, max_items}` and `OneOf`. New `Schema` hooks: `view_warnings` (a create judged against the live state), `summary_fields_of(kind)`, `hidden_unless(item)` (left out of reads until a query filters on that field) and `append_only(kind)`.
- Ops: `add_asset` (one op for a new asset with its ids, place, meters, photos and links; always unconfirmed), `add_meter {id, name, unit, kind}`, `record_meter`, `locate`, `record_location`, `assess {id, confidence}` (the op's `reason` is the review's reason; `OpCtx` now carries `reason` and the kernel's `now`), `confirm`, `ignore` (a non-owner gives a reason: rule `AS-006`, F-036 #2; a blank reason is refused), `import_asset {source, external_id, seen_at?, fields}` (matches on `import.source` + `import.external_id`; a re-import only moves `seen_at`). `record_meter`, `locate` and `record_location` are merge-safe: `apply` takes them in `ops` with no plan, and they do not count against the create limit.
- CLU rules: `AS-001` handles are unique among live assets; `AS-002` a non-owner leaves an asset confirmed only at `review.confidence >= 0.9` (except a new one a person adds in the Portal), and only when that review was written by the owner, an agent or a person (the role TRON stamped on the write, never `review.by`; the batch may assess and confirm together); `AS-003` a reading is never changed (links to it are still allowed); `AS-004` a reading names a live asset and one of its meters (or `@location` with a live place or a GPS fix, and a live receiver), with a value and unit that fit, an `at` no more than 5 minutes ahead of the kernel's clock, and source `manual` only from the owner, a person or an agent; `AS-005` `corrects` names another reading of the same asset and meter; `AS-006` a non-owner setting `confirm` to `ignored` (by any op) gives a reason; `AS-007` a connector cannot write `review`, can set `confirm` only to `unconfirmed`, and can give `import` only to an asset with none or keep the same source and id; `AS-008` a non-owner correcting a reading the owner made gives a reason; `AS-009` one live asset per import identity (source and external id), judged under the writer lock, so concurrent imports cannot both create.
- CLU change rules now see the value written (`Change::value`) and the fields a create sets (judged with `created_kind`; nothing in them was set before, so KR-001 is unaffected).
- `import_asset` matches an existing asset by its import identity, else by `external_ids` for that source (`ha` -> `ha_device`, `victron`, `saw` -> `saw_instrument`, `eero`), so an asset made by hand is not duplicated by its import. A connector's `record_meter` defaults to source `device`; `record_location` refuses `manual` (use `locate`).
- Bare dates in `at` are read in the home zone (F-013, an `OffsetFn` from the home zone setting). The location run is a sliding 30-minute window.
- Reads: computed `meters`, `location` (`{place, since, source, confirmed, reading}`), `log` (up to 10 items `about` it, newest first) on an asset, `corrected_by` on a reading. Unconfirmed and ignored assets are hidden from `find`, from `where`, from `@places`/`@meters` and from the brief's counts and lists until the query filters on `confirm`; places and readings are not listed in plain finds (`kinds` names them). Registries `@places` (with asset counts by location) and `@meters`, each from one pass over the readings. Brief section `review` (unconfirmed, highest confidence first). The brief's `next` works out urgency only for kinds that compute it (`Schema::computes`), so no asset's computed fields run there.
- Location rule numbers (0.8, three in 30 minutes) and `auto_confirm_min` (0.9) are constants shown in `@meters`, not config keys yet.
- Not yet: `suggest_asset`; meter-based series (WP-7b); `get include` (computed fields cover meters, location and log); a stored asset-to-readings index (an asset's own reads scan the readings once); the thresholds as config keys (follow-up issue); whether text meters holding a MAC or an IP are masked (for the owner).

## 6. Attachments (`flynnos-blobs`, WP-3, WP-8)

- **Store:** `<data_dir>/blobs/sha256/ab/cdef…`, write-once (temp file, fsync, rename, fsync dir). The id carries the algorithm. Same bytes are stored once.
- **Blob record** (a ledger event, not an item): `{hash, size, mime (sniffed from bytes, never the extension), first_seen, by}`.
- **Attaching** is a link `attachment` with `meta{filename, caption}`; `detach` unlinks. Nothing is deleted automatically (F-104): a stored blob stays, also after `detach`, and the store only grows toward its quota (`get @system` shows `blobs.used_bytes` against `blobs.limit_bytes`). **Forget a file** (F-103, FT-1554): the owner alone, on one fresh passkey check, one file at a time (`forget_file {blob, uses}` through `/api/v1/owner/begin|finish`; `POST /api/v1/owner/file` reads names, size, every use and what blocks it). No agent, MCP, CLI or plain Portal session can. A confirmed or live rule or procedure that needs the file blocks it. The ledger records `BlobForgotten` first and every reader refuses from then on; then the bytes are deleted and the preview cache cleared, and every start repeats that for every forgotten hash. The same bytes cannot be uploaded again. Names, links and history stay; text pulled out of the file into an article is no longer shown but stays in the permanent history. Older backups still hold the bytes (`docs/design/backups.md`). The Portal's button is not built yet.
- **Limits:** 512 MiB per blob, store quota in config; over the limit is `payload_too_large`.
- **Upload paths:** a local path (stdio agents, only under configured roots), base64 ≤1 MiB inline, or `POST /blobs` on the HTTP transport (web view, phone). URL fetch comes later (needs an HTTP client).
- **Derivatives**, keyed `(hash, deriver, version)`, made by a separate worker process with time and memory limits: image thumbnail (EXIF stripped; GPS dropped unless the owner turns it on per item), PDF page count + text + first-page render, archive manifest from the central directory or tar headers only. Archive guards: entry cap 10,000, total uncompressed cap 4 GiB, ratio cap 100, no nested expansion, refuse `..`, absolute paths, symlinks and overlapping entries.
- **Reads:** `get` returns `{blob, filename, mime, size, caption, preview?}` and one MCP `resource_link` content block `flynn://blob/sha256:…` per file (the row names the hash once, in `blob`; FT-1050); the bytes come through MCP `resources/read` on that URI (F-036 #3, **pending #222**: a template `flynn://blob/sha256:{hash}`, read scope, at most 8 MiB, checked against the hash); image bytes only with `view=full` or `show`; always a text line too.

## 7. Recurrence (`flynnos-recur`, WP-7)

**Series `RS-n`:** `template` (kind, subject, fields, tags, category, links such as `about AS-7`), `triggers[]` (≥1, combined whichever first), `anchor` `start|planned|due` (default `due`; the other dates keep their offset from it), `missed` `keep|catch_up|skip`, `warn` `{days?, units?}`, `end` `never | {until:When} | {after:n}`, `state` `active|paused|ended`, server-kept `last_done {at, meters{}}`, `open` (the one open instance), `count`.

Triggers:
- `{"calendar":{"freq":"daily|weekly|monthly|yearly","interval":1,"by_day?":["SA"],"by_month_day?":[1],"by_month?":[3]}}` (an RRULE subset);
- `{"since_done":"P6M"}` (ISO 8601 duration, from `last_done.at`);
- `{"meter":{"asset":"AS-7","meter":"odometer","every":5000}}` (from `last_done.meters`).

Rules:
1. **One open instance.** Closing it (any resolution) spawns the next in the **same ledger batch**; the plan preview shows it ("closing FT-40 opens FT-41, due 2027-06-05 or at 109,230 mi").
2. A `done` close records `last_done.at` and the latest reading of each meter used by a trigger (or the `record_meter` in the same plan). `wont_do` does not move `last_done`.
3. The instance's anchor date = the earliest date among calendar and since-done triggers. Meter triggers set the instance's computed `due_meter {asset, meter, at_value}`; a projected date from usage rate is shown as `estimate`, never written as `due`.
4. Missed calendar dates: `keep` = next occurrence after the previous anchor, even if already past (stays overdue); `catch_up` = first occurrence on or after now; `skip` = like `catch_up`, and each skipped occurrence is recorded on the series.
5. Changing a date on an instance is an exception for that copy only. `update_series` changes the rule; `apply_to_open:true` also re-dates the open copy.
6. Pausing closes nothing; resuming spawns an instance if none is open.

Evaluation is a pure function `next(series, now, readings) -> Next` with an injected clock, so it is tested without a store.

## 8. The MCP contract (WP-9 to WP-11)

### 8.1 Tools

Always loaded (`anthropic/alwaysLoad`, F-023): `brief`, `find`, `get`, `plan`, `apply`. Deferred (Claude's tool search): `history`, `capture`, `comment`, `claim`, `release`, `record`, `upload`, `show`. Every tool: strict input (`additionalProperties:false`), `structuredContent` plus a text mirror, `max_bytes` (default 24000, 500..200000), `cost_hint`. Every write takes `idempotency_key` and returns MWS `write-result/0.1` at `structuredContent.mws`.

| Tool | Input (sketch) | Output (sketch) | Batch form |
|---|---|---|---|
| `brief` | `{since?:"m:120", limit?:1..50, sections?:[]}` | §8.4 | sections chosen in one call |
| `find` | `{queries:[Query]≤10, max_bytes?, cost_hint?}` (always a list; one query is a one-item list; the `Query` schema is inline, no `$ref`); `Query = {view?, kinds?, state?:open\|closed\|unconfirmed\|any, filter?, text?, fields?, order?, group_by?, limit?, cursor?, count_only?}` | `{results:[{query:0, cols:[…], rows:[[…]], count, next_cursor?, truncated?, narrow?}]}` | many queries, one budget split evenly; an unused share passes on |
| `get` | `{ids:[…]≤100, view?:summary\|work\|full\|history, fields?, include?:["links","backlinks","comments","attachments","meters","readings","location","log","instances"]}` | `{items:[{id, v, …}], missing:[]}` | ids may mix namespaces and `@registries` |
| `history` | `{targets?:[…]≤50, since?:"m:N", limit?}` | `{entries:[{id, v, seq, by, at, op, changed, reason?, receipt}]}`; with `since` a feed and `next` marker | many targets |
| `plan` | `{ops:[Op]≤200, claim?}` | `{plan_id, expires_in_s, preview:[…], effects:{created, updated, linked, closed, spawned}, warnings:[], apply:{…}}` or `{problems:[…], conflicts:[…], draft?}` (FT-1643: a refused plan's ops are kept 10 min; `ops:[{op:"fix_draft", draft, edits}]` sends only the fix, which passes every check again) | the batch |
| `apply` | `{plan_id, idempotency_key}` | write-result + `{created:{"$e":"FT-41"}, versions:{}}` | — |
| `capture` | `{ideas:[{subject, body?, tags?, category?, start?, planned?, due?, sparked?:ref, origin_note?, links?}]≤200 (was ≤20; F-021 paste-many), idempotency_key}` | write-result + `{created:["FT-90",…]}` | many |
| `comment` | `{comments:[{id, body, reply_to?}]≤50, idempotency_key}` | write-result + ids `FT-21#c4` | many, all or nothing |
| `claim` | `{ids?:[…]≤50, renew?:[{id,token}]≤20, ttl_s?, note?, idempotency_key}` | `{claims:[{claim, token, items:{id:gen}, expires_in_s}]}` | many |
| `release` | `{claims:[{claim, token?}]≤20, reason?, idempotency_key}` | write-result per claim | many; token-less only for the owner (§8.2.2) |
| `record` | `{readings:[Reading]≤500, idempotency_key}` | `{created:["RD-…"], warnings}` | many (devices, imports) |
| `upload` | `{files:[{path} \| {base64, filename}]≤20, idempotency_key}` | `{blobs:[{blob, size, mime, existed}]}` | many |
| `show` | `{what:"tree\|graph\|board\|roadmap\|burnup\|map\|asset_log", ids?, query?, format?:app\|png\|mermaid}` | MCP App or image + text legend | — (after the UI decision, #36) |

`capture`, `comment` and `record` write straight away because they only create or append and cannot conflict; inside they run the same plan and apply in one engine call, with the same idempotency, journal and receipt (§9 Q1). Everything else that changes state goes through `plan` then `apply`.

### 8.2 Plan ops

Common keys: `op`, `as?` (handle `$x`), `id` | `targets` | `where`(+`all`), `expected_version` (single `id` form), `reason?` (≤300; required for an agent changing an owner-set field, §2; F-021), `for_each` + `template` (expanded before validation; `{i}`, `{value}`, `{prev}`). Limits: 200 ops, 50 creates, 100 links, 200 targets per op (tuned later).

| Op | Args | Version? |
|---|---|---|
| `create` | `kind, fields, parent?, links?:[{type, to}], tags?` | — |
| `update` | `set?, unset?` (may set `kind`) | yes |
| `move` | `parent` (ref, handle or null) | yes |
| `close` / `reopen` | `resolution?, status?` / — | yes |
| `void` | — (soft delete) | yes |
| `link` / `unlink` | `from, type, to, note?, anchor?, meta?` / `link:"LK-n"` | no / link id |
| `tag` / `untag` | `tags[]` | no |
| `merge_tags` | `from[], into` | no |
| `add_category` / `archive_category` / `unarchive_category` | `code, label, parent?` / `code` / `code` | owner for top level |
| `attach` / `detach` | `blob, filename, caption?` / `link:"LK-n"` | no / link id |
| `add_meter` | `asset, name, unit, kind` | asset version |
| `record_meter` | a Reading | no |
| `locate` / `record_location` | `asset, place` / a location Reading | no |
| `assess` / `confirm` / `ignore` | `confidence, reason` / — / — | yes |
| `create_series` / `update_series` | `fields` / `set, apply_to_open?` | — / yes |
| `ask` / `answer` | `on?, subject, choices, recommendation` (creates a `question` that `blocks` each `on` ticket, and sets each `on` ticket that has a waiting status to waiting `owner`) / `answer` (owner only, verbatim; clears the wait, §8.2.1) | — / yes |
| `comment` | `id, body` (so a close and its note are one batch) | no |
| `save_view` / `delete_view` | `name, query, fields?, group_by?, order?, shared?` | — / yes |
| `undo` | `receipt:"rc-N"` (within 15 min; interim inverse ops now, §8.2.3; `mws-engine` `Domain::inverse` after WP-12) | conditional, per field |

#### 8.2.1 `answer` clears waiting on the owner (F-021 #4)

`answer` closes the question as `answered` and, in the **same batch**, for each ticket the question `blocks` (its `ask.on`) whose `waiting_on` is `owner`: unsets `waiting_on` and puts the status back to the one before the `ask` (read from history; if none, the kind's first `todo` status). A ticket still blocked by another open question stays waiting, and the preview says why. The preview lists each knock-on (`FT-97 asked→answered`, `FT-88 waiting(owner)→doing`, `FT-88 unblocked`), so the UI always previews an answer. `waiting_on=owner` set by hand, without a question, is not touched.

#### 8.2.2 Owner release (F-021 #4, F-015 #2)

The owner may `release` any claim without its token: owner beats claims. The claim ends, its generation moves on so the holder's next write gets `stale_generation` and re-reads, and the release is a ledger record shown in each item's `history` (`op:"release", by: owner, holder, reason?`). A non-owner without the token is refused `not_permitted`. The plan preview of any owner edit on a claimed item says "ends claude's claim" (F-020 #3).

#### 8.2.3 Interim `undo` (F-021 #5)

Built now on the interim engine, for the ops the tickets view uses. `undo {receipt}` is a plan op like any other: TRON reads the receipt's journal record and builds inverse ops, previews them, CLU judges them, and they apply all or nothing with their own receipt (so undoing an undo redoes).

| Op in the receipt | Inverse | Refused (with the reason) when |
|---|---|---|
| `update` `set`/`unset` | set each field back to its before value, or unset it | a field it would revert no longer holds the value the receipt wrote (per field, as §2: "claude changed `planned` after; undo would revert it") |
| `update` that set `kind` | — | always `not_supported` in the interim |
| `close` | `reopen` to the status before, `resolution` unset; a spawned series copy is voided if untouched since | the item was reopened, edited in a closed field, or the spawned copy changed |
| `reopen` | `close` with the resolution and status before | the item changed status since |
| `tag` / `untag` | `untag` / `tag` of only the tags the receipt actually added / removed | that tag was changed again since |
| `link` / `unlink` | `unlink` that `LK-n` / a new link with the same type, ends, note, anchor, meta (a new `LK-n`, #107) | the link is gone already / re-adding it breaks a rule (cycle, cardinality) |
| `comment` | **not undoable**: it stays, and the preview lists it under `kept` | — |
| any other op (`create`, `capture`, `void`, `move`, series, …) | — | `not_supported`, naming the op |

Limits: 15 minutes from the receipt; only the receipt's actor or the owner may undo it; an agent's undo that changes an owner-set field needs a `reason`. A refusal is a `conflict` (state moved) or `not_supported` with the op and field, never a silent partial undo. WP-12 swaps the inverse builder for the engine's `Domain::inverse` with the same tests.

**As built (#109, `flynnos-tron/src/undo.rs`).**
- TRON expands each `undo` op before the planner, reading the receipt's records from the ledger (the batch's `first_seq..+count`: item history, link records added or removed, comments). The inverse ops are ordinary core ops and run through the planner, CLU and apply; their paths are `/ops/<i>/undo/<k>`, so a problem or a KR-001 refusal points into the undo. The reason on the `undo` op applies to all its inverse ops. The plan preview gets one row `{op:"undo", receipt, by, inverse:[ops], kept:[comments], expires_in_s}`; the apply's engine record carries `undoes:["rc-N"]`.
- Order of the inverse ops: reopen, update, untag/tag, links (newest first), close. Each item op pins the item's current version, so any write between plan and apply refuses the apply as `conflict` (never partial).
- Per-field check is by value: a field must still hold what the receipt left; a tag must still be as the receipt left it and not touched by a later tag record; a removed link must not be live again; a made link must still be live (removed by its exact `LK-n`, which the ledger records, so no `made` floor is needed on this path).
- Who may undo: the owner, or the receipt's writer, meaning the same agent name (any session) *and* the role TRON stamped on the write. A name alone (names are self-asserted) never reaches a write stamped as the owner's. Past 15 minutes the code is `illegal_state`; the window is checked at plan and again at apply on the same clock. The same receipt twice in one batch is `invalid_argument`.
- An undo is not the setter of what it puts back: its engine record lists `restored: [[item, pointer, undone receipt]]` (every field it sets back, `/closed` when it reopens or closes, `/fields/tags` when it re-adds or removes tags), and KR-001's owner check looks past it to whoever set the value before the undone write. So an owner value restored by an agent's undo stays owner-set (and undoing that undo needs a reason). Links the same way: a link an undo makes again is listed as `["link", from, type, to, rc]`, and `link_made_by_owner` treats the new `LK-n` as made by whoever made the link the undone write removed. F-025's answer gate in the planner judges the inverse ops like any op: an agent's undo can never set or unset an answer. Claims, releases, settings writes, `create`, `move`, `void` and kind changes are `not_supported`; a receipt of comments only is `not_supported` ("comments cannot be undone").
- Interim gaps: comments are written by the fused `comment` writer, never inside a plan, so a receipt does not hold both a change and a comment yet (the `kept` list is built for when it can); nothing spawns series copies yet (WP-7b), so "void an untouched spawned copy" is not built.

### 8.3 Errors and warnings

Closed codes: today's 18 (`invalid_argument`, `not_found`, `conflict`, `locked`, `stale_generation`, `claim_expired`, `claim_not_found`, `version_required`, `idempotency_key_reused`, `plan_not_found`, `plan_expired`, `not_permitted`, `read_only`, `illegal_state`, `cycle`, `cursor_invalid`, `unavailable`, `internal_error`) plus `too_many`, `not_supported`, `payload_too_large`. Each carries `path` (JSON Pointer into the request), `fix`, and `legal_next`. Warnings (never block): `likely_duplicate` (score), `similar_tag` (score), `missing_acceptance`, `meter_went_backwards`, `suggest_asset`, `idle_claims`, `category_added`, `inherits_project`.

### 8.4 `brief`

Default ≈600 tokens, ids and one-line rows only:
`marker`; `changed` (counts by kind and the top rows since the marker); `mine` (claims held, expiring soon); `active` (by holder); `blocked` (with blockers); `waiting_on_owner` (open questions with their choices); `overdue` and `due_soon` (date and meter); `new_ideas` (count + newest 3); `unsorted` (count); `review` (unconfirmed assets, count + top by confidence); `dangling` (links to voided items); `categories_added`; `next` (3 suggestions by urgency, each with a reason); `warnings`.

### 8.5 Saved views

`VW-n {name Slug unique per owner, query (a find Query), fields?, group_by?, order?, shared:bool, by}`. `find {view:"overdue"}` runs one; extra filter keys narrow it. Built in: `inbox` (new ideas, unsorted), `ready`, `overdue`, `waiting-on-owner`, `review` (unconfirmed assets), `asset-log` (needs `filter.about`). The web view reads the same records.

### 8.6 Token rules

1. `find` rows are columnar (`cols` once, `rows` as arrays); `get` objects omit nulls, defaults and empty lists.
2. Ids are short handles; never internal numbers or hashes beyond the blob id.
3. Default views are small: `summary` = id, v, subject, status, due, holder.
4. A cut result says `truncated` and names the narrowing argument; `cost_hint` gives the estimate and the cheaper call.
5. Plan results are compact (`{created:{"$e":"FT-41"}}`) unless `verbose`.
6. Tool descriptions carry one or two examples each; the model summary (`Registry::describe`) stays under 1.5 KB; `tools/list` for the core profile stays under 12 KB (CI check).
7. Bodies and comment threads appear only when asked for (`view=full` or `include`).

### 8.7 What waits on `mws-engine`

Today `flynnos-mcp` uses its marked interim plan/apply (`interim.rs`). PR #30 implements the engine traits (`Domain`, Atomic `Journal`, `HoldStore`) but the engine itself has no `plan`/`invoke_safe` yet. Until it does:
- **Built now on the interim engine:** every op in §8.2, including the interim `undo` of §8.2.3 (F-021 #5), all reads, `capture`/`comment`/`record`/`upload`, batch `claim`/`release`.
- **Wait for engine `plan`/`invoke_safe`:** the switch of `plan`/`apply` and the fused writers to the engine (WP-12); `undo` for every op (needs `inverse` in the engine's commit path); `for_each` through the engine (reserved there as `not_supported`; FlynnOS keeps expanding it before handing steps over); engine-minted `v:` tokens if they differ from the ledger counters.
- **Naming bridge:** the MCP surface keeps `expected_version` and `claim`; `flynnos-mws` maps them to the engine's `if_version` and fenced holds.

## 9. Points for the owner (yes/no, Claude's recommendation)

No external AI has been asked about these yet; each needs that round before the owner decides.
1. `capture`, `comment` and `record` write in one call (create or append only, same idempotency and journal) instead of plan then apply? **Yes**: idea capture must be the fastest action (F-011 #1), and these cannot conflict.
2. ~~A stale version is not a conflict when only merge-safe changes happened in between?~~ **Decided wider by F-021 #3:** any non-overlapping change is re-planned; only a real field overlap conflicts (§2).
3. Category: two levels, top level owner-only, agents may add second-level codes, default `unsorted`? **Yes** (§4.4).
4. A non-owner may confirm an imported asset only at confidence ≥ 0.9? **Yes** (F-008 leaves the number open).
5. Add `in_project` as a link type and a minimal project item now, owned by the Projects crate? **Yes**: tickets need a project link before the Projects design (F-006).

## 10. Work packages

Each is one PR with its own tests, sized for one agent. `∥` = can run in parallel with the others in its wave.

**Wave A (start now, all ∥)**
- **WP-1 `flynnos-items` registry and numbering.** `Registry` of plugins; per-prefix dense numbering; new field types (§2); kind change with `extra`; `void`; bulk `targets`/`where`; merge-safe conflict rule. *Accept:* two kinds share `FT` numbering 1..n with no gaps; `FT-3` survives replay; a `where` close over 3 items fails with `conflict` if one changed between plan and apply; a tag by agent B does not make agent A's status update conflict, a status change does; kind change moves unknown fields to `extra`; existing tests pass.
- **WP-3 `flynnos-blobs` store.** Content-addressed write-once store, blob records, refcount, `forget`. *Accept:* same bytes twice give one file; a crash between temp write and rename leaves no blob and no record; sniffing labels a PDF renamed `.jpg` as PDF.
- **WP-7a `flynnos-recur` rule engine (pure).** `next()` for the three triggers, anchors, missed styles, warn and end. *Accept:* table tests: 6-month-or-5,000-mi, whichever first; `keep` vs `catch_up` vs `skip` after a 3-period gap; month-end and DST in `America/New_York` and a no-DST zone (`Asia/Tokyo`); `after:n` ends the series.
- **WP-9 batch reads and coordination (#34).** `find.queries[]`, `history.targets[]`, `comment.comments[]`, `release.claims[]`, `claim.renew[]`, one split budget. *Accept:* 3 queries in one call share `max_bytes` and each reports its own `truncated`; a 50-comment batch with one bad id writes nothing and names `/comments/17/id`; replay by key returns the first receipt.

**Wave B (after WP-1)**
- **WP-2 `flynnos-links`.** Link records, namespaces, rules table, backlink projection, cycles (batch-aware), cardinality, dangling report; existing item links migrate through a TRAIL upcaster. *Accept:* a `blocks` cycle made across two ops in one plan is refused `cycle` at both locations; a backlink appears with no second write and survives rebuild-from-empty; voiding an item lists its links in `dangling`; `link type=parent` is refused with the `move` fix.

**Wave C (after WP-2; all ∥)**
- **WP-4 `flynnos-tickets`.** Kinds, statuses, groups, fields, categories, tags with `similar_tag`, computed fields, `ask`/`answer`. *Accept:* close of a `bug` picks `fixed` and `resolution=done`; `waiting` without `waiting_on` is refused; `maintenance` without `about` is refused; `ready` excludes a ticket with an open blocker or a future `start`; `tagx` vs `tags` warns; non-owner top-level category refused.
- **WP-5 `flynnos-assets`.** Assets, places, meters, readings, corrections, location rule, imports/assess/confirm. *Accept:* a reading is never changed by any op; `corrects` hides the old one in reads, not in history; manual location holds against one weak radio reading, yields to a 0.9 one and to three in 30 minutes; non-owner confirm at 0.85 is `not_permitted`; re-import with the same external id does not duplicate; sensitive fields are masked in the text mirror.
- **WP-6 `flynnos-projects`.** *(built, GH #237: the `PJ-n` project, `ST-n` stages and `SP-n` steps with `needs`/`tracks` links, computed waiting and progress, `get @roadmap`, CLU `PJ-001`..`PJ-003`; `in_project` inheritance on create is still open.)* `PJ-n` kind and `in_project` rule with inheritance. *Accept:* a second `in_project` on one ticket is refused; a child created under a parent with a project inherits it and the preview says so.
- **WP-8a attachments.** `attach`/`detach` ops, `upload` tool (path roots, base64, `POST /blobs`), `get` attachment rows and `resource_link`. *Accept:* the same file attached to two tickets is one blob and two links; detach deletes no bytes; a path outside the roots is `not_permitted`.

**Wave D (after C)**
- **WP-7b recurrence wiring.** Series kind, `create_series`/`update_series`, spawn-on-close in the same batch, `due_meter`, brief entries. *Accept:* closing an instance shows the spawned one in the preview and creates it atomically; `wont_do` leaves `last_done` alone; a meter reading past the point makes the instance `overdue`.
- **WP-10 MCP surface for the model.** Plan ops of §8.2 through the registry, `capture`, `record`, `get.include`, registries (`@categories` etc.), error codes and warnings, tool descriptions with examples, `tools/list` size check in CI. *Accept:* an epic with 12 children, tags, a project link and blockers is one `plan` + one `apply`; a 20-idea `capture` returns 20 ids; MWS `writecheck` and the MCP conformance suite pass.
- **WP-11 brief v2 and saved views.** §8.4 sections, urgency ordering, `VW-n`, built-in views. *Accept:* default brief under 2,400 bytes on the 500-ticket fixture; `find {view:"overdue"}` equals the same query written out.
- **WP-8b preview worker.** Archive manifests (std only) first; image thumbnails and PDF text after a dependency choice (§9 follow-up). *Accept:* zip-slip, symlink, overlapping-entry and ratio-bomb fixtures are refused within the time limit.

**Waits on S.A.W.**
- **WP-12 switch to `mws-engine`.** After the engine ships `plan` and `invoke_safe`: move `plan`/`apply` and the fused writers onto it through `flynnos-mws`, delete `interim.rs`, add `undo`. *Accept:* the whole MCP test suite passes unchanged on the engine; idempotency survives a restart.

**Wave T: the tickets view (F-020, F-021)** — engine pieces first (∥), then the UI in order T-1 … T-5.
- **Interim undo** (§8.2.3, #109), **per-field re-plan** (§2, #110), **answer clears waiting** (§8.2.1, #111), **owner release without token** (§8.2.2, #112), **reason + last setter** (§2, #113; KR-001 lands with K-2, PR #106), **seen marker storage** (§11.4, #114).
- **T-1** (#115) list + full ticket + kind editors · **T-2** (#116) lanes + moves (§11.1–11.2) · **T-3** (#117) quick capture + question panel (§11.3) · **T-4** (#118) search, saved views, bulk (§11.5) · **T-5** (#119) since-you-looked + clash banner (§11.4, §11.6).

**After the UI discussion (#36):** `show` and the web view.

## 11. Human view: the tickets view (F-020, F-021)

The Mac tickets view (F-020) on the same store and the same TRON ops as agents; it adds no write path of its own. Single-field edits without knock-ons apply at once with undo; anything with a knock-on (close, unblock, spawn, ending a claim, answer, kind change, bulk) shows the plan preview first (F-020 #3).

### 11.1 Lanes (F-021 #2)

Every open ticket is in exactly one lane, picked in this order (first match wins):

| Order | Lane | Rule |
|---|---|---|
| 1 | **Needs Flynn** | `waiting_on` names him (`owner`, `owner: …`, `flynn …`), or a `question` in status `asked`. Not a parked idea; not a ticket whose `waiting_on` is exactly `owner` while an asked question blocks it (the question is listed); not one whose `start` is still ahead (he put it off) |
| 2 | **Blocked / Waiting** | an open inward `blocks`, or group `waiting` with `waiting_on` not `owner` (part, weather, `agent:…`); the card says which |
| 3 | **Ideas** | group `backlog` (the whole group, not only `idea`) |
| 3 | **To do** | group `todo` |
| 3 | **In progress** | group `active` |
| — | **Done** | group `done` or `canceled` (canceled dimmed, with its resolution), within the Done window (setting: today / 7d / 30d). A closed ticket is always in Done, whatever its links. |

Voided tickets are in no lane. Order within a lane is `urgency`; there is no manual rank, so a card can't be dragged to reorder within a lane.

### 11.2 Lane moves (F-020 #4, F-021)

A move is a plan. A plain status change applies at once with undo; a close, a promote or a link previews. `—` = refused with the reason shown.

| Kind | → Ideas | → To do | → In progress | → Blocked / Waiting | → Needs Flynn | → Done |
|---|---|---|---|---|---|---|
| idea | — | promote | `exploring` or promote | blocker, or `parked` + `waiting_on` | suggest a question (a parked idea is never listed) | close: `promoted`/`dropped` |
| task | `backlog` | `todo` | `doing` | blocker, or `waiting` | `waiting` + owner | close |
| chore | — no backlog | `todo` | `doing` | blocker only | suggest a question | close |
| errand | — no backlog | `todo` | — goes straight to done | blocker only | suggest a question | close |
| maintenance | — no backlog | `todo`/`scheduled` (picker) | `doing` | blocker, or `waiting_parts` | `waiting_parts` + owner | close (+ spawn) |
| purchase | `wanted` | — no to-do | `researching` | blocker, or `ordered` | `ordered` + owner | close |
| build | `backlog` | `todo` | `doing`/`review` (picker) | blocker, or `waiting` | `waiting` + owner | close |
| bug | `new` | `confirmed` | `fixing`/`review` (picker) | blocker, or `waiting` | `waiting` + owner | close |
| question | — no backlog | `open` | — ask or answer it | blocker only | `asked` + owner | close: `answered` = answer panel / `dropped` |
| decision | — no backlog | `proposed` | `discussing` | blocker only | suggest a question | close: `decided`/`rejected` |
| epic | `backlog` | `todo` | `active` | blocker only | suggest a question | close (open children listed, F-015 #3) |

- **Into Blocked / Waiting** asks "blocked by which ticket, or waiting on what?": a ticket adds a `blocks` link (status unchanged); a reason (part, weather, `agent:…`) sets the kind's waiting status and `waiting_on`. Kinds with no waiting status get the blocker link only.
- **Into Needs Flynn** sets the kind's waiting status and `waiting_on = owner`. Kinds with no waiting status get "ask a question about it instead" (`ask on=…`): the question shows in Needs Flynn and the ticket in Blocked / Waiting, blocked by the question.
- **Into Done** is `close` with its preview: resolution/status picker, spawned copy, tickets it unblocks, the claim it ends.
- **Out of Ideas** into To do or In progress for an `idea` = **promote**: kind picker, then the kind-change preview (§2).
- **Out of Blocked** (open blocker): a plain drag is refused, naming the blockers, with one-key choices: close the blocker, remove the link, cancel. Out of a waiting not on Flynn: sets the target status and unsets `waiting_on`.
- **Out of Needs Flynn**: a question opens the answer panel (§8.2.1); any other ticket sets the target status and unsets `waiting_on`.

### 11.3 Capture and questions (F-021 #1)

- **Quick capture** from anywhere: one line = one idea, written by `capture` (no preview; receipt + undo). Pasting several lines makes **one idea per non-empty line, in one `capture` call** (≤200 lines; more is refused before sending, with the count).
- **`n`** asks the kind first, then only that kind's required fields (maintenance: the asset).
- **Question panel:** keys `1`–`8` pick a choice, Claude's recommendation is highlighted, `a` writes a free answer; sending previews the `answer` with its knock-ons (§8.2.1).

### 11.4 "Since you last looked" (F-021 #1)

- The **seen marker** is a per-ticket last-seen version for Flynn: `{FT-n: v}`. It is a **per-user view setting**, kept with the user's saved views, **not in the ticket**: writing it never bumps a ticket version, never appears in a ticket's `history` and never conflicts. It is updated when Flynn opens a ticket, and by "mark all seen".
- A row whose version is above its marker gets a dot; the detail pane highlights the fields changed since (from `history`), with who changed them and the `reason` (§2).
- **As built (#114, `flynnos-tron/src/settings.rs`).** Stored in TRON's **settings namespace**: a journal-only DISC batch (engine record `{"settings":1,"ns":"seen","user":"<agent>","marks":[["FT-3",5]]}` plus the seal), written only by TRON under the store lock and folded back by TRON at start. It is in no item record: no version bump, no `history` entry, no conflict, not undoable. Per user = per principal agent name. Marks merge by maximum (a marker only moves forward), so `mark_seen` takes no version or key, and a mark that moves nothing writes nothing. API: `Tron::mark_seen(who, [(id, Some(v) | None)])` (≤1000 items), `Tron::mark_all_seen` (one batch, ≤100,000), `Tron::seen(user)`, `Tron::since_seen(user, ids)` → rows `{seen, unseen, changes:[{version, rc, agent, role, op, fields, reasons, mine}]}`. A row is `unseen` when it was never marked or someone else changed it after the marker (the user's own writes do not count). MCP: `get`/`find` take `seen:true` and add `seen`, `unseen` and `changed_since_seen` (`get`: each change; `find`: fields, writers, reasons). Marking is a merge-safe op applied **inline** (F-023: no new tools): `apply {ops:[{op:"mark_seen", ids:[…] | items:{"FT-3":"v:4"} | all:true}], idempotency_key}` with no plan (`Tron::mark_seen_inline`); the key binds only when a marker moved. It shares the one `apply {ops}` path with #130's merge-safe item ops: a batch of only `mark_seen` goes to `Tron::mark_seen_inline` (`Tron::is_seen_batch`), every other batch to `Tron::apply_inline`, which refuses `mark_seen` mixed with item ops (`not_supported`: send it alone). `mark_seen` inside a plan is `not_supported`. Inline `mark_seen` goes as one batch under one key, all or nothing (up to 100,000 marks; `all:true` skips voided items); a replay answers with the same shape as the first call. Saved views (`VW-n`) are meant for the same namespace (`ns:"views"`).

### 11.5 Search, saved views, bulk (F-021 #1)

- Full-text search over subject, body and comments (`find.text`; sensitive fields excluded); typing `88` or `FT-88` jumps to the ticket.
- Switching between saved views (`VW-n` and the built-ins), in both list and lanes.
- **Bulk:** select, then one op with `targets` (≤200, more is `too_many`). Bulk is **always previewed**, even for a plain field change, and undoes as one receipt.

### 11.6 Clash banner (F-021 #3)

When an agent writes a ticket Flynn has open, a banner says who changed which fields and why; fields not being edited refresh in place. On save, a non-overlapping change is re-planned (§2) and the result notes it. Only a real field overlap shows the side-by-side view (yours / theirs / original): keep mine, take theirs, or edit. Never a silent overwrite.
