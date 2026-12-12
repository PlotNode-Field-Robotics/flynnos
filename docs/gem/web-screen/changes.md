---
id: changes
kind: web-screen
summary: Recent changes: the dated status updates, and below them every raw change with undo inside the window
spec_hash: 39b5721f4befb31c
---

# changes

What got done, at `/changes` (All screens, then Recent changes). The page has two parts.

## Status updates

The main part is a timeline of status updates (`SU-n`), newest first. Each one is a short block: the date and time, a health chip when one was set (On track, At risk, Off track, Complete), a title, a few lines of text, links to what it is about, and who wrote it. A corrected one says when and by whom. **Show older** brings the next ten; the whole log is there, not only the last day. A new one appears by itself.

Say "update status" to Claude and it writes one covering what happened since the last. They are written there, not on this page. Before the first one the page says what the list is for.

Example: "Dec 12, 2026, 10:15 AM · On track · Shed wired", three bullet points, and a link to FT-1.

Why: the raw list shows machine batches, so to a person nothing ever seemed to change (FT-677, F-079).

## Every change (raw)

Below the timeline, closed until you open it, is the list of recent change sets. A change set is one batch of writes that went in together (one TRON receipt, `rc-12`): an agent's tidy-up of ten tickets is one row, not ten. Each row shows who made it, when, why (the reason recorded with it, or "No reason was recorded"), how many items it touched with a few titles, and what kinds of change it made (update, close, tag).

Where undo is allowed the row has an **Undo** button and says how long it has left. Where it is not, the row says why in plain words instead of a dead button:

- **Too late.** Undo works for 15 minutes after a change (the window TRON already uses for the `undo` op). After that the row stays, marked too late, with how old it is.
- **Someone else's change.** Only a change's own writer, or the owner, may undo it. You are signed in on the Portal as a person (`flynn`, role human), not as the owner, so an agent's change shows the rule and no button. The page does not widen anyone's rights; to take back an agent's batch, ask the agent to undo it, or change the items by hand.
- **Already undone.** The row names the undo that took it back.
- **Touched records the Portal does not show.** If a batch also changed a record the Portal never displays (a person record), the row describes only the shown items, says "this change also touched records the Portal doesn't show; undo it from a desk session", and has no button.
- **Not covered.** Undo covers edits, closes, reopens, tags and links; a batch that created, moved or removed items has no button.

An undo is itself a recorded change: written as you (`flynn`, on the web), with a reason ("Undone from Recent changes (Portal)"), listed in the same list as its own row. Undoing an undo is whatever TRON allows (it puts the first change back, if nothing has touched those fields since). Reasons are shown only when they are safe to show: from a write that ties each reason to its item, for shown items only, and only when the change touched plain, known fields (never a sensitive one). Otherwise the row says "No reason was recorded."

Nothing is erased: history stays, and the undo is a new entry that puts the old values back.

You can only undo what you were shown. The click sends the receipt and the version of the row the page read; if the items have moved on since (someone edited one, or it was already undone), the server answers with a conflict, nothing is undone, and the page says so and reads the list again. A change that has dropped off the list (older than a day, or beyond the newest 30) cannot be undone from here.

Example: you close three tickets on your phone by mistake. Recent changes shows "You (Portal), 1 minute ago, 3 items (close)". Tap **Undo**: they reopen, and a new row "Undid rc-12" appears.

Why: a batch of writes should be one thing you can take back in one tap, without opening each item (F-065.2, F-024.6), and the page must never offer an undo the rules would refuse or pretend a change can be undone after its window.

## The routes behind it

All need a signed-in session (an agent token is refused), like every route but health and build, and the write is checked for same-origin like every other Portal write.

- `GET /api/v1/status-updates`: `{now_ms, total, updates: [...], next}`, newest first. Each update: `id`, `at_ms`, `who {name, role}`, `title`, `health`, `body` (Markdown), `edited {at_ms, by}` or null, and `items [{id, kind, title}]` (only records the Portal may show). `limit` is 1 to 50 (default 10); `before=SU-12` gives the ones before it, and `next` is the value to send for the next page, or null. Person ids are scrubbed from every text. Read only.
- `GET /api/v1/changes`: `{now_ms, window_s, changes: [...]}`, newest first, the last day and at most 30. Each change: `receipt`, `v` (a version of what the row showed), `who {name, role}`, `at_ms`, `age_s`, `why`, `items {count, sample[]}`, `actions`, `undoes`, `undone_by`, and `undo`: either `{allowed: true, expires_in_s}` or `{allowed: false, code, reason}` (`too_late`, `not_permitted`, `not_supported`, `touches_hidden`, `already_undone`). Takes no parameters. Claims, uploads and settings writes are not change sets and are not listed.
- `POST /api/v1/changes/undo` with `{receipt, v, idempotency_key, reason?}`. The receipt must be in the list now with that very `v`: not listed is 404 `not_listed`, a moved-on row is 409 `changed_since_listed`, too late is 409 `too_late`, not yours is 403 `not_permitted`; each answer carries a plain `message` and `refresh: true`. Otherwise it plans one `undo` op and then applies that plan, through the same runner as every Portal write: the shared write checks, TRON's own undo (its window, its rights, its per-item version pins, so a field that changed since is a `conflict` and nothing is half-undone), and the same provenance as a command from the Portal. There is no second undo implementation. The `v` and the listing are not authorisation: they only stop a click on a stale page, and TRON decides again at apply time. A retry of a click that already went through gets 409 `changed_since_listed` ("it may already have been undone"), and the same idempotency key replays in TRON without writing twice.
