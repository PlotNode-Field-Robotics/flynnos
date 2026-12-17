---
id: undepend
kind: plan-op
summary: Remove the wait of a stage on another stage
spec_hash: 53a73f485e5b11c4
---

# undepend

Removes a dependency between two stages. It stands for an `unlink` of the `needs` link.

## What it needs

- `stage`: the stage that waits, like `ST-3`.
- `on`: the stage it waited for, like `ST-1`.

## What comes back

An `unlink` of the `needs` link. A stage that waited only on that one is no longer waiting.

## When it fails

- `not_found`: an id that is not a live stage.
- `invalid_argument`: the two are the same, a field is missing, or an unknown property.

## Example

```json
{"op":"undepend","stage":"ST-3","on":"ST-1"}
```

## See also

- [depend](../plan-op/depend.md): add one
- [unlink](../plan-op/unlink.md): the core op it becomes
