---
id: revise
kind: plan-op
summary: plan/apply op `revise`
spec_hash: 1e50043e7a646696
---

# revise

Save a new version of an attached file: the viewer's save (F-024). The attachment link is swapped for one to the new blob, with the same filename, caption and note, in one batch.

```
upload {"files":[{"base64":"...","filename":"notes.md"}],"idempotency_key":"k-up-1"}
plan {"ops":[{"op":"revise","link":"LK-7","from":"blob:sha256:<old>","blob":"blob:sha256:<new>"}]}
```

- `link`: the attachment's `LK` (from `get` on the item, or `attached` in `get @view/...`).
- `from`: the blob the edit started from. If the link no longer holds it (someone saved first, or it was detached), the plan is a `conflict`: read the file again and edit the current version. Claude never overwrites a file it did not read.
- `blob`: the new version, from `upload`. It must have been uploaded; it may not equal `from`; in phase 1 both must be text (a picture cannot replace a note).

Every save is a new blob, so nothing is lost: undo puts the old version back, and the old bytes stay until nothing has them attached for 30 days. No approval wait: an agent's revise applies directly, like any other op (F-024 #6).

Phase 1 edits text and Markdown only. PDF marks, spreadsheet cells and Word paragraphs come later as their own typed ops.
