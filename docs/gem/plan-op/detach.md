---
id: detach
kind: plan-op
summary: Remove an attachment from an item, by its link number
spec_hash: fbf1af37de498991
---

# detach

Removes an attachment from an item. The file itself stays stored.

## What it needs

- `link`: the attachment's record, like `LK-41`. It is the `lk` of the row under `attachments` in `get {"ids":["FT-12"],"view":"work"}`.
- or `id` and `blob` (or `filename`), the way `attach` names the file: `{"op":"detach","id":"FT-12","blob":"blob:sha256:<64 hex>"}`. More than one match is refused with the LK ids to pick from.

## What comes back

A plan row for the link removed. The file stays in the store: nothing is deleted automatically, also when no item has it attached; only Flynn can forget a file for good. Undo puts the attachment back as a new link.

## When it fails

- `invalid_argument`: the link is not an `attachment`. The fix says to use `unlink`.
- `conflict`: the link was already removed.
- `not_found`: no such link.
- `locked`: someone else claimed the item.

## Example

```
{"op":"detach","link":"LK-41"}
```

A typo in a link id cannot remove a `blocks` or `parent` link this way.

## See also

- [attach](../plan-op/attach.md): add a file
- [unlink](../plan-op/unlink.md): remove any other link
