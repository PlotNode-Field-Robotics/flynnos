# Tickets model research: fields, taxonomy, recurrence, links, attachments

Date: 2026-12-05. For FlynnOS `docs/design/tickets.md` sections 4.2 to 4.5. Nothing decided. External AIs were not consulted, so questions carry only Claude's recommendation.

## 1. What other systems teach

| System | Lesson for FlynnOS |
|---|---|
| Taskwarrior | Separate dates: `due`, `scheduled` (earliest start, makes it "ready"), `wait` (hidden until), `until` (auto-delete); relative dates are computed only at creation, a known trap. https://taskwarrior.org/docs/using_dates/ . Urgency is a computed weighted sum (due 12, blocking 8, blocked -5). https://taskwarrior.org/docs/urgency/ |
| OmniFocus 4 | Three dates: Defer (available), Planned (scheduled for work), Due (must be done). Repeats: Regularly or From Completion, anchored on one date with the others shifting together, "catch up automatically", end Never/On date/After N. https://support.omnigroup.com/documentation/omnifocus/universal/4.7.1/en/inspector/ |
| Todoist | "Date" = when you plan to start, "deadline" = hard cutoff; repeats go on the date. https://www.todoist.com/help/articles/introduction-to-deadlines-in-todoist-uMqbSLM6U?lang=en |
| Things 3.23 (Aug 2026) | Moving a repeating item asks "Make Exception" or "Update Rule"; "Create Next Copy" early. https://macrumors.com/2026/08/19/things-3-23-brings-long-requested-overhaul-of-repeating-to-dos |
| Org-mode | Repeaters: `+1m` fixed (missed periods stay overdue), `++1w` catch up, `.+1m` restart from completion; warning period `-3d`. https://orgmode.org/manual/Repeated-tasks.html . Properties with `_ALL` allowed values and subtree inheritance. https://orgmode.org/manual/Property-Syntax.html |
| Home Assistant | Core to-do item is tiny: uid, summary, status, due (date or tz-aware datetime), description, completed. https://developers.home-assistant.io/docs/core/entity/todo . The community Maintenance Supporter adds time, counter (odometer, resets on completion), threshold, runtime-hours and compound AND/OR triggers; states ok/due_soon/overdue; sensor due dates are not predicted as fact. https://awesome.ecosyste.ms/projects/github.com%2Filuebbe%2Fmaintenance_supporter |
| Linear | Relations: related, blocking, blocked. https://linear.app/docs/issue-relations . Sub-issues inherit priority and project; optional parent/child auto-close. https://linear.app/docs/parent-and-sub-issues |
| Jira | A link type is a name plus outward and inward wording (Blocks / is blocked by; Duplicates; Clones; Relates to). https://confluence.atlassian.com/adminjiraserver/configuring-issue-linking-938847862.html |
| Plane | Same pattern for custom relations (Tests / tested by). https://docs.plane.so/work-items/custom-relations . Types own their custom properties (mandatory per property); on type change, non-fitting values move into the description. https://docs.plane.so/work-item-types |
| Vikunja | Inverse pairs (subtask/parent, duplicate, blocking, precedes/follows, copied) plus symmetric related; inverse set automatically. https://vikunja.io/docs/task-relation-kinds |
| GitHub | Org-level issue types, sub-issues, blocked-by/blocking (GA Aug 2025). https://github.blog/changelog/2025-04-09-evolving-github-issues-and-projects/ , https://github.blog/changelog/2025-08-21-dependencies-on-issues/ |
| Tana | A supertag is a field template; "extend" makes a sub-type. https://outliner.tana.inc/learn/features/supertags |
| Notion / Fibery / Anytype | Notion relations are one-way unless made a synced pair. https://www.notion.com/help/relations-and-rollups . Fibery relations are always two-way, with cardinality. https://fibery.com/llms-full.txt . Anytype shows links and backlinks as relations. https://doc.anytype.io/anytype/documentation_cn/ji-chu/relations/backlinks |
| W3C Web Annotation | Link "motivations" (linking, tagging, questioning, describing...) and selectors pointing inside a resource (TextQuote, Fragment). https://www.w3.org/TR/annotation-model/ |
| Beads (agent tracker) | Built for agents: `blocks`, `related`, `parent-child`, `duplicates`, `supersedes`; `bd ready` = no open blockers; atomic claim; hash IDs; compaction of old closed work. https://raw.githubusercontent.com/steveyegge/beads/main/README.md |

## 2. Agent-operated trackers: what the evidence says

- **Turns cost more than bytes.** One Claude Code job (find, read, comment, hand back): Linear MCP 141k tracker tokens in 6 to 8 turns, Beads 75k, a brief-plus-chained-command tool 42k in 3 turns. Vendor-written, one workflow. https://dev.to/prateek_vortex/what-does-your-issue-tracker-cost-your-coding-agent-i-measured-it-1m57
- **Tool surface is a tax.** GitHub's full MCP surface is 42k to 55k tokens over 93 tools; the 26-tool set is about 4.2k. https://getunblocked.com/blog/github-mcp-token-cost/
- **Anthropic's tool guidance:** consolidate workflows, readable names over UUIDs, a concise/detailed switch, actionable errors. https://www.anthropic.com/engineering/writing-tools-for-agents
- **Loops:** outputs inviting re-verification amplified tokens up to 142x; limits must be structural (call depth, count, session cost). https://arxiv.org/html/2602.14798
- **Failure modes to design against:** near-duplicate tags and tickets, wrong kind picked from an unexplained list, time-zone confusion, and agents stuffing fields into the body when the schema has no slot.

The core loop (brief, find/get, plan/apply) already fits this; the model below keeps the base small so rows stay cheap.

## 3. Recommendations for 4.2: fields

**Base fields (every ticket):** `id` (FT-n), `subject`, `kind`, `status`, `resolution` (done, won't do, duplicate, obsolete; set on close), `category`, `tags`, `priority` (none, low, normal, high, urgent), `body`, `comments`, `created`, `updated`, `closed`, `created_by`, `updated_by`, `holder` (from claims).

**Dates: split Joshua's one due date into three, all optional**, with all-day or tz-aware datetime:
- `start` = hidden from "ready" lists until then (Taskwarrior wait, OmniFocus defer);
- `planned` = when it is meant to be done (scheduled/planned);
- `due` = the hard deadline.
Relative dates ("start = due minus 7d") should be stored as rules and re-derived when `due` moves, avoiding Taskwarrior's trap.

**Computed, not stored:** `urgency` (Taskwarrior-style weights, shown in `brief`), `ready` (no open blockers, start passed), `epic` (nearest ancestor of kind epic), `overdue`/`due_soon`.

**"Name":** recommend dropping it as a separate field and adding an optional short `handle` (e.g. `kia-oil`) usable in place of FT-n. Two title fields invite duplicate text.

**"What sparked it":** a typed link `sparked_by` to any item (a source record, message, reading, other ticket), plus an `origin_note` text when there is no item ("heard a squeal driving home").

**Per-kind fields** (Plane types, Tana supertags, Org `_ALL`): each kind declares extra typed fields, required flags and its status list. Examples: maintenance gets `asset`, `meter_at_completion`; bug gets `severity`, `repro`; purchase gets `vendor`, `cost`; build gets `repo`, `acceptance` checklist. On kind change, non-fitting values go to a visible `extra` bag, not the body.

**Status workflow:** shared status groups (backlog, todo, active, waiting, done, canceled) that views and `brief` understand; each kind maps its own statuses onto them (build: todo, in progress, review, done; errand: todo, done). `waiting` carries `waiting_on` (Joshua, a part, weather, an agent).

**Rule against sprawl:** a new base or kind field must be used by a view, a rule or `brief`. Otherwise it is a tag or body text.

## 4. Proposed kind / category / tag / project split

| Bucket | Question it answers | Cardinality | Who edits the list |
|---|---|---|---|
| **Kind** | What sort of work is it? Decides fields and statuses. | exactly 1 | closed list, change = design change |
| **Category** | Where in life does it live? | exactly 1, a tree (max ~3 levels): Vehicles > Kia; Home > Solar; FlynnOS > Plugins; SPA > Site | Claude may add leaves; top level is Joshua's |
| **Tags** | Cross-cutting filters: needs-part, outdoors, phone-call, quick | 0..n, flat | free, but `plan` warns on a new tag that is close to an existing one |
| **Project** | Which finite outcome does it serve? Ends. | 0..1 link | items of their own |
| **Epic** | Which big chunk of work is it part of? | via `parent` | a ticket of kind epic |

Starter kinds: task, chore, maintenance, errand, purchase, build, bug, idea, question, decision, epic, each with a one-line description and two examples in the tool schema.

Test: changes fields or workflow = kind; is "where it lives" = category; a filter across areas = tag; finishes = project or epic.

**Assets (new, recommended):** "the Kia" and "solar charge controller #2" are things, not tickets. Make them core items (or knowledge-store items) with meters (odometer, runtime hours, firmware version). Tickets link to them with `about`. "Everything done to the Kia" becomes one backlink query, and meter recurrence reads from here.

## 5. Recommendations for recurrence (part of 4.2)

A **series** (template ticket plus rule) spawns **one open instance at a time**; each instance is a normal ticket linked `instance_of` the series. Completing it records the date and meter reading and spawns the next.

Rule = one or more triggers, combined "whichever first" (OR) by default:
- **calendar:** RRULE-style (every 3rd month, first Saturday);
- **since done:** interval from the last completion (Org `.+`, OmniFocus From Completion);
- **meter:** every N units of an asset meter since last done (5,000 mi, 500 h), using delta from the reading at completion;
- **threshold/sensor:** later, with the hardware stages.

Options: anchor (start, planned or due; the others shift with it), missed handling (keep overdue `+`, catch up `++`, skip), warning window (`due_soon` N days or N units before), end (never, on date, after N), and "exception vs update rule" when an agent moves one instance. Meter-based due dates projected from usage rate are shown as estimates, never written as a hard `due`.

Example: Kia oil = series {category Vehicles>Kia, kind maintenance, asset Kia, triggers: meter odometer +5,000 mi OR since-done 6 months, warn 300 mi / 14 d}.

## 6. Recommendations for 4.5: one link graph in the core

- **Store each link once**: `{id, from, to, type, created_by, at, note?, anchor?}`. A link type has a name plus outward and inward wording (Jira, Plane). Backlinks are a projection indexed on `to`, rebuilt by TRAIL, never a second write. Consistent by construction, unlike Notion's one-way option or paired writes.
- **Endpoints are typed refs** across plugins: `ticket:FT-21`, `list:item/…`, `cal:event/…`, `note:…`, `ks:doc/…`, `asset:kia`, `blob:sha256:…`.
- **Anchors** borrowed from W3C Web Annotation selectors: page or text-quote inside a PDF or article ("torque spec, p. 212 of the manual").
- **Core link types** (about 10, registry extendable by design change):

| Type | Outward / inward | Rules |
|---|---|---|
| parent | parent of / child of | one parent, no cycles; drives roll-ups and computed epic |
| blocks | blocks / blocked by | no cycles; feeds `ready` |
| relates | relates to (symmetric) | none |
| duplicates | duplicates / duplicated by | closing as duplicate sets resolution |
| supersedes | supersedes / superseded by | none |
| sparked | sparked / sparked by | origin |
| references | references / referenced by | docs, articles, files, decisions |
| about | is about / subject of | asset or person or place |
| instance_of | instance of / has instances | recurrence |
| scheduled_as | scheduled as / schedules | ticket to calendar event or reminder |
| attachment | has attachment / attached to | to blobs |

- **Links are writes** under MWS: plan/apply, idempotent, versioned. Deleting an item tombstones its links and reports them in `brief`.

## 7. Recommendations for 4.4: attachment store

- **Blobs are immutable and content-addressed** (Perkeep pattern: mutable state built from immutable blobs). ID `sha256:<hex>`, with the algorithm in the prefix so it can change later. The same bytes attached to ten tickets are stored once.
- **Attachment record is separate metadata**: filename, sniffed MIME (never trust the extension), size, caption, uploaded_by, plus links from items. Delete = unlink; blobs are freed by refcount GC after a grace period; a deliberate "forget" purges.
- **Derivatives keyed by (blob, derivation version):** image thumbnails (EXIF stripped, GPS kept as a field only if Joshua agrees); PDF page count, extracted text, first-page render; archive manifest (entries, sizes, ratio).
- **Archive safety:** list from the central directory only, never extract for preview. Cap entry count, total uncompressed size and ratio. No nested-archive expansion. Reject `..`, absolute paths and symlinks (Zip Slip: https://developer.android.com/privacy-and-security/risks/zip-path-traversal ). Reject overlapping entries: non-recursive overlap bombs reach ratios above 28 million (https://www.usenix.org/conference/woot19/presentation/fifield ). Inspect in a worker with time and memory limits.
- **Upload paths:** from a local path (stdio agents on the Mac), from a URL, or HTTP upload returning the hash; then `attach` by hash inside a plan.
- **What MCP returns:** content blocks are text, image, audio, `resource_link` and embedded resource, with `audience`/`priority` annotations; resources carry `size` and text or base64 `blob` (https://modelcontextprotocol.io/specification/2025-11-25/server/tools , .../server/resources ). `get` returns metadata, a handle and `resource_link` (`flynn://blob/sha256:…`) by default. Images (thumbnail or PDF page render) only on `view=full` or `show`. Always a text mirror: tickets-mcp-web.md notes that claude.ai reportedly drops resource links and PDFs, and that Claude Code may drop images that come beside structured content.

## 8. Questions for Joshua (yes/no, Claude's recommendation)

1. Drop "name" as its own field and use subject plus an optional short handle (like `kia-oil`)? **Yes.**
2. Three optional dates (start, planned, due) instead of one due date? **Yes.**
3. Category: exactly one per ticket, in a tree like Vehicles > Kia? **Yes.**
4. Kind decides a ticket's extra fields and its status list? **Yes.**
5. Make things like the Kia and charge controller #2 their own items (assets) with meter readings, which tickets link to? **Yes.**
6. Recurring tickets: one open copy at a time, due by date, by time since last done, or by miles/hours, whichever comes first? **Yes.**
7. Epic = a ticket of kind epic, with sub-tickets at any depth. Project = its own item that finishes. **Yes.** (This changes the draft's separate "epic link" field into a parent link; filters by epic still work.)
8. Claude may create new tags freely, with a warning when one looks like an existing tag? **Yes.**
9. Keep GPS location from photo attachments, for the map view? **No by default**; keep it only when a ticket is place-tied.
