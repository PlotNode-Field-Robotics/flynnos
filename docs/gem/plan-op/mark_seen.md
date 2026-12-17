---
id: mark_seen
kind: plan-op
summary: Move your own seen marker on items forward, so get and find can show what changed since
spec_hash: ea9a94179805da15
---

# mark_seen

Records which version of an item you have seen. Later `get` and `find` calls with `"seen":true` show what changed since. Markers belong to the caller's agent name and only move forward.

## What it needs

Exactly one of:

- `ids`: a non-empty list of item ids, marked at their current version.
- `items`: an object of id to version, like `{"FT-3":"v:4"}`, marked at the version you were shown.
- `all`: `true`, to mark every item that is not voided.

Send it to `apply` with `ops` and an `idempotency_key`, in a call with only `mark_seen` ops (up to 200). It needs no plan and is not mixed with item ops. One call may move at most 100000 markers, all or nothing.

## What comes back

`data.seen` maps each id to the version now marked (a count when there are more than 50) and `moved` counts the markers that really moved. A call that moves none writes nothing and says `no_change`. Otherwise it gives a receipt.

## When it fails

- `invalid_argument`: none or more than one of `ids`, `items`, `all`; `all` not `true`; an empty list; a bad version; or a version the item has not reached.
- `not_found`: an item does not exist.
- `too_many`: more than 100000 markers.
- `not_supported`: sent to `plan`, or mixed with other ops.

## Example

```
{"ops":[{"op":"mark_seen","ids":["FT-3","FT-4"]}],"idempotency_key":"k-seen-001"}
```

## See also

- [get](../mcp-tool/get.md): `seen` shows the markers
- [find](../mcp-tool/find.md): the same for rows
- [apply](../mcp-tool/apply.md): takes it inline
