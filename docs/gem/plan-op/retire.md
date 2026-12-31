---
id: retire
kind: plan-op
summary: Retire a rule, instruction or procedure version (owner only)
spec_hash: 0f068a537658b477
---

# retire

Retires a record: it stops being served and what retired it is kept: a decision, or the rule or procedure version that replaces it. Only the owner can. It stands for an `update` setting `state` to `retired` and `retired_by`.

## What it needs

- `id`: a rule, instruction or procedure, like `RL-4`.
- `by`: the decision that retires it, like `F-069` or `F-069.3`. A rule may instead name another rule that is `live`, the one that replaces it, like `RL-96`. A procedure may instead name the newer version that replaces it, like `PRC-5`. At most 40 characters.
- `expected_version`: optional.

## What comes back

An `update` of the record. A retired procedure version can still be loaded by its digest (`get @skill/<name>@sha256:<hex>`) by whoever pinned it, and never comes back: a new version does.

## When it fails

- `not_permitted`: the caller is not the owner. Propose a retirement in a comment.
- `invalid_argument`: `by` is not a decision id (or a rule id for a rule, a procedure id for a procedure), or an unknown property.
- `not_found`: `id` is not a live rule, instruction or procedure; or, for a procedure, `by` does not exist, is not a decision, or is not a newer version of the same procedure.
- `not_found`: a rule's `by` names a rule that is not `live`, or itself.
- `illegal_state`: it is retired already, or a procedure is not `live` (void a proposal instead).

## In the Portal, with your passkey

A live rule's page has **Retire this rule**. You choose what replaces it (another live rule, or a decision you set to `decided` yourself), and for a safety rule you read one more warning. Face ID / Touch ID then signs exactly this rule, the version shown and that replacement. One check retires one rule. There it must be a `live` rule, `by` must be a live rule or a decision you decided yourself (not one an agent wrote as decided, and not a legacy decision), and `expected_version` is required. If either record changes between the check and the write, nothing is written.

## Example

```json
{"op":"retire","id":"RL-4","by":"F-069.3"}
```

## See also

- [confirm](../plan-op/confirm.md): the opposite step
- [propose](../plan-op/propose.md): a new procedure version
