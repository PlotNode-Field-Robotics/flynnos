---
id: kora_score
kind: plan-op
summary: Mark Kora's suggestions right, wrong, noise or missed, one at a time or a group, as an agent's mark
spec_hash: 3a9aa2aea54a5dc2
---

# kora_score

Scores what Kora would have done in warn mode: one suggestion, a list of them, or every row of a playbook, device and day. The mark is stored as an agent's, with your agent name and the door you came through, and is never shown or counted as Flynn's.

## What it needs

- `verdict` (required): `right` (the same as `agreed`: a person or Claude later did the same fix), `wrong` (it would have acted but should not have), `noise` (nobody needed it) or `missed` (an incident she had no plan for).
- `note` (required): why, up to 500 characters.
- Exactly one of:
  - `target`: one id, a would-have (`wh-...`; its device copy counts too) or, for `missed`, an incident id, or a `miss-...` record to keep (`missed`) or withdraw (`noise`).
  - `targets`: 1 to 200 such ids.
  - `where`: `playbook`, `device` and `day` (`YYYY-MM-DD`, home time zone), at least one of them. Only rows with no mark yet are covered, unless `include_scored` is `true`.
- `ns`: `real` (default) or `lab`.

No other key is allowed. The mark's writer and door are taken from your connection and cannot be sent. It goes alone in its plan (or beside `kora_miss`), never with item ops, and it has no inline `apply`: the plan has to show how many rows it covers first.

## What comes back

`plan` returns a `plan_id` (like `pl-k3`), `rows` and, per op, how many rows it covers by playbook, device and day, how many already carry Flynn's mark (yours is then kept in the history but not counted, because his mark wins), how many replace your own earlier mark, and a sample. Nothing is written. `apply` with the `plan_id` stores one mark per row and says how many it stored, how many count and how many stay as history only. A device copy and a Kora copy of one event are one row. Old `new_template` rows are not rows.

`missed` on an incident id stores one `miss-` record for that occurrence only (the plan names it under `occurrences`): a problem that comes back reopens its old incident and is a new occurrence, which a score of the first does not cover.

A newer mark of yours on the same row replaces your older one; every mark stays in the history. Enough proof to talk about turning an action on is at least 10 right and none wrong over 14 days, per playbook and device, and it is only evidence: turning an action on is Flynn's own decision.

## When it fails

- `invalid_argument`: no `verdict` or `note`, none or more than one of `target`, `targets`, `where`, an empty `where`, a bad day, or a key that is not listed, such as `by`.
- `not_found`: an id is not a counted would-have, or no row matches (rows already scored are left out).
- `not_supported`: Kora is off, or the op is mixed with item ops, or sent to `apply` without a plan.
- `plan_not_found`, `plan_expired`: plan again.

## Example

```
{"op":"kora_score","where":{"playbook":"oom_kill","device":"DV-13","day":"2026-12-21"},"verdict":"right","note":"same fix by hand"}
```

## See also

- [kora_miss](../plan-op/kora_miss.md): record a miss she never saw
- [plan](../mcp-tool/plan.md): preview first
- [apply](../mcp-tool/apply.md): store the marks
