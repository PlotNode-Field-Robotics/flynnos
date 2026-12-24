---
id: revise
kind: plan-op
summary: Save a new version of an attached text file, in place of the old one
spec_hash: 1e50043e7a646696
---

# revise

Swaps an attachment for a newer version of the same file: the viewer's save. The old link goes and a new one to the new blob comes, with the same filename, caption and note, in one step.

## What it needs

- `link`: the attachment's record, like `LK-7` (from `get` on the item).
- `from`: the blob the edit started from.
- `blob`: the new version, from `upload`. It may not equal `from`.

Both files must be plain text for now (a picture cannot replace a note). Every save is a new blob, so nothing is lost: the old bytes stay in the store (nothing is deleted automatically). No version of the item is needed.

## What comes back

A plan row marked `revise`, with `revises` naming the old blob. Undo puts the old version back.

## When it fails

- `conflict`: the link no longer holds `from`, because someone saved first or it was detached. Read the file again and edit the current version.
- `invalid_argument`: a blob id that is not `blob:sha256:` and 64 hex digits, `blob` the same as `from`, or a file that is not text.
- `not_found`: the new blob was never uploaded, or no such link.
- `locked`: someone else claimed the item.

## Example

```
{"op":"revise","link":"LK-7","from":"blob:sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","blob":"blob:sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
```

## See also

- [upload](../mcp-tool/upload.md): store the new version first
- [attach](../plan-op/attach.md): add a file
- [detach](../plan-op/detach.md): remove one
