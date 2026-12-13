---
id: reopen
kind: plan-op
summary: Put a closed item back to its open status
spec_hash: 641339054b6e3fc2
---

# reopen

Opens a closed item again. The kind may put it back into its open status.

## What it needs

- `id`: the closed item.
- `expected_version`: the `v` you read (see [update](../plan-op/update.md); `targets` and `where` work too, and `where` looks at closed items).
- It takes no `resolution`.

## What comes back

A plan row with the item id and, when the kind moves it, the `status` change. For a ticket that is the kind's first open status.

## When it fails

- `illegal_state`: the item is not closed.
- `conflict`, `version_required`, `not_found`, `locked`: as for `update`.

## Example

```
{"op":"reopen","id":"FT-5","expected_version":"v:6"}
```

## See also

- [close](../plan-op/close.md): the other direction
- [update](../plan-op/update.md): version rules
