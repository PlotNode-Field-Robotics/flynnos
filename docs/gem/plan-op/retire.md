---
id: retire
kind: plan-op
summary: Retire a rule, instruction or procedure version (owner only)
spec_hash: 0f068a537658b477
---

# retire

Retires a record: it stops being served and the decision that retired it is kept. Only the owner can. It stands for an `update` setting `state` to `retired` and `retired_by`.

## What it needs

- `id`: a rule, instruction or procedure, like `RL-4`.
- `by`: the decision that retires it, like `F-069` or `F-069.3`. A procedure may instead name the newer version that replaces it, like `PRC-5`. At most 40 characters.
- `expected_version`: optional.

## What comes back

An `update` of the record. A retired procedure version can still be loaded by its digest (`get @skill/<name>@sha256:<hex>`) by whoever pinned it, and never comes back: a new version does.

## When it fails

- `not_permitted`: the caller is not the owner. Propose a retirement in a comment.
- `invalid_argument`: `by` is not a decision or procedure id, or an unknown property.
- `not_found`: `id` is not a live rule, instruction or procedure; or, for a procedure, `by` does not exist, is not a decision, or is not a newer version of the same procedure.
- `illegal_state`: it is retired already, or a procedure is not `live` (void a proposal instead).

## Example

```json
{"op":"retire","id":"RL-4","by":"F-069.3"}
```

## See also

- [confirm](../plan-op/confirm.md): the opposite step
- [propose](../plan-op/propose.md): a new procedure version
