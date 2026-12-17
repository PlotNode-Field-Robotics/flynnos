---
id: track
kind: plan-op
summary: Tie a roadmap step to the ticket, epic, article or asset that does its work
spec_hash: 35447fc2b67232ed
---

# track

Says which item does a step's work. It stands for a `link` of type `tracks` from the step.

## What it needs

- `step`: the step, like `SP-3`, or a `$handle`.
- `item`: what does the work: a ticket, an epic, a Codex article or an asset, by id or `$handle`.
- `note`: optional, passed to the link.

## What comes back

A `link` of type `tracks`. When every tracked ticket or epic is closed the step counts as done.

## When it fails

- `not_found`: `step` is not a live step.
- `invalid_argument`: `step` and `item` are the same, a field is missing, or an unknown property.
- `illegal_state` (`PJ-003`): the link was refused: only a step tracks, and never itself.

## Example

```json
{"op":"track","step":"SP-3","item":"FT-87","note":"the wiring job"}
```

## See also

- [untrack](../plan-op/untrack.md): remove it
- [depend](../plan-op/depend.md): order stages
- [link](../plan-op/link.md): the core op it becomes
