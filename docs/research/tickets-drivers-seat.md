# FlynnOS tickets: Claude in the driver's seat (first pass, 2026-12-05)

Joshua asked me to imagine I am attached to the ticket system over MCP and walk through using it. This is that walk-through, written as me, from what I actually do in a working day on FlynnOS. Research findings (sea-lite, MWS, S.A.W., the newest MCP spec) will refine it; nothing here is final.

## 1. A session starts: "where are we?"

**What I do today:** read a log file, a decisions file, the Project board and open PRs, which costs thousands of tokens and still misses things.

**What I want:** one call, `brief`, that returns, in a few hundred tokens:
- what changed since my last session (my session marker is kept server-side);
- what is in progress and who holds it (me, another agent, Joshua);
- what is blocked, and on what;
- what Joshua is waiting on, and what is waiting on Joshua;
- the next 3 suggested pieces of work, each with a one-line reason.

It returns IDs and short handles, not full bodies. When I want depth I ask for it by ID.

**Visual:** with "show me", the same brief comes back as a small dashboard card (MCP App or image): stage progress bar, a blocked-chain graph, and a "waiting on Joshua" list. Joshua can tap through it on his phone later.

## 2. Planning: one shot, previewed first

**Ask:** "Stage 1 is tickets plus MCP; break it down."

**What I want:**
- **`plan` (dry run).** I send the whole tree in one request: the epic, about 12 children, fields, tags, estimates of size (not time), dependencies, acceptance checks and links to design docs. It answers with:
  - exactly what would be created, each item with a temporary handle (`$e1`, `$c3`);
  - every validation problem at once, not one per round trip (missing field, a dependency cycle, a duplicate of an existing ticket with a similarity score);
  - a rendered preview: the tree, and a dependency graph picture showing the critical path;
  - a `plan_token` that fixes this exact preview.
- **`apply(plan_token)`.** Atomic: all of it or none. Handles map to real IDs. Applying the same token twice is a no-op that returns the same IDs (idempotent).
  - If something changed in between (another agent touched a parent), apply refuses with a precise conflict: what changed, by whom, and a fresh dry run ready to look at.
- **"What if" on changes, not just creates:** "what happens if I move #14 to stage 2?" returns what else moves (children, dependants), which dates or orders shift, and who is affected.

## 3. Working a ticket

- **Claim it.** `claim #21` gives me a lease that expires unless renewed, so a crashed agent never holds work forever. Other agents see "held by Claude-build-2 since 10:14" and do not start the same thing.
- **Read it at the right depth.**
  - `get #21 view=work` returns the acceptance checks, the linked code paths, the last 3 comments, and the open questions. It leaves out history and full threads.
  - `view=full` and `view=history` exist when I need them. Field selection works on every read.
- **Attach evidence as I go.** Link a PR, a CI run, a test result, a commit, a screenshot or a log excerpt, typed so it can be queried later. When the PR merges, the ticket moves by itself, without me remembering to do it.
- **Leave a trail.** A worklog note is one short call. Notes are append-only, so the history is honest.
- **Ask Joshua a question from inside the ticket.** The ticket shows "waiting on Joshua". The question surfaces in his brief, on ntfy, and in the web view, as a yes/no or multiple choice with my recommendation. His answer is recorded verbatim on the ticket. This replaces the decisions-in-chat-scrollback problem: the question, his answer and the decision live together.

## 4. Many agents at once

- **Each writer has an identity:** Claude main, Claude build-1..8, Smoke bots, Grok, Joshua. Every change records who made it and in which session.
- **Optimistic concurrency.** Every item carries a version; every write says "I last saw version N". A clash is refused with a diff and a suggested merge, never a silent overwrite.
- **Field-level merging where it is safe.** Two agents adding different tags, or different comments, both succeed. Only true clashes are refused.
- **A change feed.** I can subscribe to "anything under epic X" or "anything assigned to me", so build agents learn about each other's progress without polling the board.
- **Batches are per agent.** One agent's batch can't half-apply into another's.

## 5. Looking things up: fast, cheap, exact

- **`find`.** A small query language over fields, plus text search: `stage:1 status:open blocked:true`, "tickets mentioning DISC append". Results come as compact rows with counts, then a cursor.
- **Relationship walks.** "Everything that depends on #9", "the path from here to stage 2 done".
- **Stable short handles.** IDs like `FT-21` that read well in commits and chat.
- **Answers about the work, not just rows:** "how many items closed this week per stage", "which tickets bounced back from review twice". Charts on request.

## 6. Visuals I would actually use

These are mostly for Joshua's sake; I read the structure, he reads the picture.

| Visual | What it shows |
|---|---|
| Roadmap | Stages 0–9, progress per stage. |
| Dependency graph | The critical path highlighted, blocked items in red. |
| Burn-up per stage | Counts, not hours, since there are no time estimates. |
| Board | Columns by status, swimlanes by agent, to see who is doing what right now. |
| Map | For tickets tied to places, such as field-link pods, solar or Starlink, later stages. |
| Attachments | Inline pictures and PDFs: a datasheet, a wiring photo, a screenshot. |

Each visual is one call returning an image or an interactive MCP App. Underneath it is the same data, so the picture is never out of date.

## 7. Feedback I want from the server

- **Errors that teach.** For example "status 'doing' is not valid; valid: open, in-progress, review, done, blocked", or "field `stage` required on items under an epic; parent's stage is 1, apply that?". Each comes with a fix I can send as is.
- **Warnings that don't block:**
  - "this looks like a duplicate of FT-12 (0.91)";
  - "this epic has no acceptance checks";
  - "you hold 4 leases, 2 idle for 30 min".
- **A cost hint on large reads:** "this returns ~8k tokens; `view=summary` is ~600".
- **Every write returns a receipt:** IDs, new versions, a short what-changed line, and an undo token for a short window.

## 8. Things I would refuse to build in

- **One tool per field or per action.** It causes tool sprawl, burns tokens, and leads to wrong picks. A handful of strong tools covers it: `brief`, `find`, `get`, `plan`, `apply`, `claim`/`release`, `comment`, `link`, `ask`, `show` (visuals), `history`/`undo`. The exact set is to be settled after the research.
- **Free-text status fields or stage fields.** These must be closed lists, checked by the server.
- **Silent partial success on batches.**

## 9. Open points for Joshua (later, after research)

- **Ticket types:** epic / task / bug / question / decision? Is a decision a ticket type? That would retire `decisions.md` into FlynnOS itself.
- **Should Joshua's verbatim words be first-class records** ("source" items) linked to the tickets and decisions they produced? That is SO-1 inside FlynnOS.
- **How much does he want to see by default** on the phone versus only on request?
- **Can Grok and the Smoke bots write, or only comment?**
