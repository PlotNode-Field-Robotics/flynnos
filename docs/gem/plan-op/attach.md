---
id: attach
kind: plan-op
summary: Attach an uploaded file to an item, with a name and an optional caption
spec_hash: f6c8099a2a98ba9e
---

# attach

Attaches an uploaded file to an item. It is an `attachment` link from the item to the blob, carrying the file name and an optional caption.

## What it needs

- `id`: the item, or a `$handle` made earlier in the same plan.
- `blob`: the id `upload` returned, like `blob:sha256:` and 64 hex digits.
- `filename`: one name, with no `/` or `\`, at most 255 characters. Optional when `upload` named the file: it defaults to the name you first uploaded the blob under (a later upload of the same bytes does not rename it). A blob only someone else uploaded has no default: name the file yourself.
- `caption`: optional, at most 500 characters.

Control, bidi and invisible characters are refused in the name and caption. The same file may be attached to many items: one blob, one link each. No version is needed.

## What comes back

A plan row for the new link. After `apply`, `get` with view `work` or `full` lists it under `attachments` with its `blob` id (the hash is named once; the viewer id is `@view/` plus the blob id, see [@view](../registry/view.md), and the result carries one `resource_link` content block per file), and the history shows it.

## When it fails

- `not_found`: the blob was never uploaded; the problem names `blob`. Use `upload` first.
- `invalid_argument`: a bad blob id, a bad `filename` (or none, for a blob no upload named), or a caption that is too long.
- `illegal_state`: the item is closed. `locked`: someone else claimed it.

Undo removes the link.

## Example

```
{"op":"attach","id":"FT-12","blob":"blob:sha256:0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f","filename":"wiring.jpg","caption":"left side"}
```

## See also

- [upload](../mcp-tool/upload.md): store the file first
- [detach](../plan-op/detach.md): remove it
- [revise](../plan-op/revise.md): save a new version
