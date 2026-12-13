---
id: move
kind: plan-op
summary: Put an item under another parent, or take it to the top level
spec_hash: 7a79bcabf894ca42
---

# move

Moves an item, and everything under it, to a new parent. Use `null` as the parent to make it top level.

## What it needs

- `id`: the item to move.
- `expected_version`: the `v` you read (see [update](../plan-op/update.md); `targets` and `where` work too).
- `parent`: required. An item id, a `$handle` made earlier in the plan, or `null`.

The `id` itself may not be a `$handle`.

## What comes back

A plan row with `from_parent`, `to_parent` and `carries_descendants`, the number of items under it that go along. A move to the parent it already has is a `no_change` warning and writes nothing.

## When it fails

- `invalid_argument`: the kind cannot have that parent (the message says which kinds it may sit under), or `parent` is missing.
- `cycle`: the new parent is the item or sits under it.
- `illegal_state`: the new parent is closed, or the item is closed.
- `conflict`, `version_required`, `not_found`, `locked`: as for `update`.

## Example

```
{"op":"move","id":"FT-9","expected_version":"v:2","parent":"FT-3"}
```

Make it top level:

```
{"op":"move","id":"FT-9","expected_version":"v:3","parent":null}
```

## See also

- [update](../plan-op/update.md): version and conflict rules
- [link](../plan-op/link.md): relate items without a parent
- [epic](../item-kind/epic.md): a common parent
