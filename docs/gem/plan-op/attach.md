---
id: attach
kind: plan-op
summary: plan/apply op `attach`
spec_hash: f6c8099a2a98ba9e
---

# attach

Attach an uploaded file to an item. It is an `attachment` link from the item to the blob, carrying the file name and an optional caption.

Examples:

- `{"op":"attach","id":"FT-12","blob":"blob:sha256:...","filename":"wiring.jpg"}`
- With a caption: `{"op":"attach","id":"AS-3","blob":"blob:sha256:...","filename":"label.png","caption":"serial plate, left side"}`
- In the same batch as the item it goes on: `{"op":"create","kind":"task","as":"$t","fields":{...}}` then `{"op":"attach","id":"$t",...}`

Rules: the blob must have been uploaded (`upload`), else `not_found`. `filename` is one name (no `/` or `\`, at most 255 characters); `caption` is at most 500. The same file may be attached to many items: one blob, one link each. Attaching takes no version and never conflicts (merge-safe, F-012). Undo removes the link.

Why: attachments are links, so they show in `get` (view work or full) as `attachments` rows with a `resource_link`, show in history, and undo like any other link.
