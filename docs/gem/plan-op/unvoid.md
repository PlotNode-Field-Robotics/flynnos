---
id: unvoid
kind: plan-op
summary: Bring a voided item back
spec_hash: 0000000000000000
---

# unvoid

Takes a [void](../plan-op/void.md) back: the item is visible again. The history keeps both writes. Links the void removed are not made again by it; `undo` of the void's receipt does that.

## What it needs

- `id`: the voided item.
- `expected_version`: the `v` you read (a voided item still reads with `get`, see [update](../plan-op/update.md)).

Who may: the owner, a person signed in on the Portal, or the agent that voided the item, within 15 minutes of the void. Anyone else is refused.

## What comes back

A plan row `unvoid` with the item. The rules judge the item as it will stand: one that was only valid while hidden (a rule code now taken, say) is refused by that rule.

## When it fails

- `not_found`: no such item.
- `illegal_state`: the item is not voided.
- `not_permitted`: you are not the owner and did not void it within 15 minutes.
- `conflict`, `version_required`, `locked`: as for `update`.
- A rule can refuse it; records that are never changed (a checkpoint, a legacy decision) and Flynn's own notes stay hidden for every agent.

## Example

```
{"op":"unvoid","id":"FT-31","expected_version":"v:2"}
```

## See also

- [void](../plan-op/void.md): hide an item
- [undo](../plan-op/undo.md): take back a whole write, a void included
