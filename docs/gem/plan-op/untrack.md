---
id: untrack
kind: plan-op
summary: Stop a roadmap step tracking an item
spec_hash: 860178ae92df950d
---

# untrack

Stops a step tracking an item. It stands for an `unlink` of the `tracks` link; the link record stays in history.

## What it needs

- `step`: the step, like `SP-3`.
- `item`: the item it tracked, like `FT-87`.

## What comes back

An `unlink` of the `tracks` link.

## When it fails

- `not_found`: `step` is not a live step.
- `invalid_argument`: the two are the same, a field is missing, or an unknown property.

## Example

```json
{"op":"untrack","step":"SP-3","item":"FT-87"}
```

## See also

- [track](../plan-op/track.md): add one
- [unlink](../plan-op/unlink.md): the core op it becomes
