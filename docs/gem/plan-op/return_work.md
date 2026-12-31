---
id: return_work
kind: plan-op
summary: Give a work order back with every line answered
spec_hash: 052af8f462fcbb60
---

# return_work

Gives an accepted work order back, saying for each line of `remaining` whether it was met. It stands for an `update` setting `state` to `returned`, `result`, and `returned`. So a line that was left out of the work cannot be dropped without a word. Only the session that accepted the order returns it (after a retake, the new one), or the owner. It goes to `apply` without a plan.

## What it needs

- `id`: the handoff, like `CP-7`.
- `result`: `done`, `partial` or `none`.
- `lines`: one entry for each line of `remaining`, as `{n, met, how, ref, why}`. `n` is the line, counted from 1, each once. `met` is true or false. `why` (up to 200 characters) is required when `met` is false. `ref` (up to 200 characters) is what shows it. `how` may be left out and is then `said`; an agent can send nothing else.
- `expected_version`: optional.

## What comes back

An `update` of the handoff.

## When it fails

- `not_found`: `id` is not a live handoff.
- `not_permitted`: another session holds it; the message names that session.
- `illegal_state`: it is not `accepted`.
- `invalid_argument`: a line is missing, answered twice or past the end of `remaining`; an unmet line has no `why`; a bad `result`; an agent sent a `how` other than `said`; an unknown property.

## Example

```json
{"op":"return_work","id":"CP-7","result":"partial","lines":[{"n":1,"met":true,"ref":"PR#12"},{"n":2,"met":false,"why":"needs a choice"}]}
```

## See also

- [accept_handoff](../plan-op/accept_handoff.md): take a work order
- [handoff](../item-kind/handoff.md): the record and its fields
