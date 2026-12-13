---
id: count_prevented
kind: plan-op
summary: Count one more mistake a rule stopped
spec_hash: fbb151d2727e684a
---

# count_prevented

Adds 1 to a rule's `prevented` count. It stands for an `update` of that one field, so what the rule says and its confirmation are untouched. Owner and agents.

## What it needs

- `id`: a rule, like `RL-12`.
- `expected_version`: optional.

## What comes back

An `update` setting `prevented` to the old count plus 1.

## When it fails

- `not_found`: `id` is not a live rule.
- `illegal_state`: the count is at its limit of 1,000,000,000.
- `invalid_argument`: an unknown property.

## Example

```json
{"op":"count_prevented","id":"RL-12"}
```

## See also

- [confirm](../plan-op/confirm.md): how a rule becomes live
- [update](../plan-op/update.md): the core op it becomes
