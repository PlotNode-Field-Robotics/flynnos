---
id: switch_live
kind: plan-op
summary: Make a confirmed rule or instruction live at the switch
spec_hash: bb27815e66bca690
---

# switch_live

Makes a rule or instruction live. The owner already confirmed it with `goes_live` set to `on_switch`, so no owner is needed now, but a reason is. It stands for an `update` setting `state` to `live`.

## What it needs

- `id`: a rule or instruction, like `RL-90`.
- `reason`: why the switch is made now. Required.
- `expected_version`: optional.

## What comes back

An `update` of `state` to `live`. Any other change to `live` is the owner's alone (`RC-001`).

## When it fails

- `invalid_argument`: no `reason`, or an unknown property.
- `not_found`: `id` is not a live rule or instruction.
- `illegal_state`: the record is not `confirmed` with `goes_live` `on_switch`.

## Example

```json
{"op":"switch_live","id":"RL-90","reason":"the nightly copy is writing the repo now"}
```

## See also

- [confirm](../plan-op/confirm.md): the owner's earlier yes
- [retire](../plan-op/retire.md): take it out of use
