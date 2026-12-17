---
id: depend
kind: plan-op
summary: Make a project stage wait for an earlier stage
spec_hash: 8846ba552e764463
---

# depend

Makes a stage wait for another stage of the same project. It stands for a `link` of type `needs`.

## What it needs

- `stage`: the stage, like `ST-3`, or a `$handle` from the same plan.
- `on`: the stage it waits for, like `ST-1`, or a `$handle`.

## What comes back

A `link` of type `needs` from `stage` to `on`. Whether a stage is waiting is worked out from these links.

## When it fails

- `not_found`: an id that is not a live stage.
- `invalid_argument`: `stage` and `on` are the same, a field is missing, or an unknown property.
- `illegal_state` (`PJ-002`): the two stages belong to different projects.
- `cycle`: the other stage already needs this one, directly or through others.

## Example

```json
{"op":"depend","stage":"ST-3","on":"ST-1"}
```

## See also

- [undepend](../plan-op/undepend.md): remove it
- [track](../plan-op/track.md): tie a step to a ticket
- [link](../plan-op/link.md): the core op it becomes
