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
  - `targets`: 1 to 200 such ids, or `{id, occurrence}` objects.
  - `where`: `playbook`, `device` and `day` (`YYYY-MM-DD`, home time zone), at least one of them. Only rows with no mark yet, or whose problem came back since their mark (below), are covered, unless `include_scored` is `true`.

One op covers at most 500 rows and one plan at most 500 in all. Two ops of one plan may not cover the same row.
- `ns`: `real` (default) or `lab`.
- `occurrence` (optional, with `target`; in `targets` inside the object): which occurrence to mark, to correct an earlier one. Send the number the row shows in `occurrence` or in `earlier_scores` (0 is the first; a row with no `occurrence` is in the first), or for an incident id the number the plan shows (1 is the first). Without it the mark is of the current one.

No other key is allowed. The mark's writer, session and door are taken from your connection and cannot be sent. The note is run through the log scrubber before it is stored, and it shows as an agent's note, not device logs. An agent may write 2000 marks and 50 missed records in 24 hours. It goes alone in its plan (or beside `kora_miss`), never with item ops, and it has no inline `apply`: the plan has to show how many rows it covers first.

## What comes back

`plan` returns a `plan_id` (like `pl-k3`), `rows` and, per op, how many rows it covers by playbook, device and day, how many already carry Flynn's mark (yours is then kept in the history but not counted, because his mark wins), how many replace your own earlier mark, and a sample (5 rows). For a `where`, `list_all` is the `get` of [@kora](../registry/kora.md) that lists every row it covers (with `day` it can also show rows only last seen that day, which are not covered). Nothing is written. `apply` with the `plan_id` and `expect_rows` (the plan's `rows`, which must match) stores one mark per row and says how many it stored, how many count and how many stay as history only. A device copy and a Kora copy of one event are one row. Old `new_template` rows are not rows.

## Each occurrence apart

An incident that closes and comes back is a new occurrence: 1 when it opened, one more for each return. Every verdict (right, wrong, noise, missed) is counted per occurrence, so two returns marked are two counts and one return marked twice is one.

On an incident id, `missed` stores one record for the occurrence it is in now: a miss that names no `occurrence` always lands on the current one, also when you meant an earlier one. A `miss-...` record is one occurrence already, so an `occurrence` sent with it is refused. The plan shows it under `occurrences`: `occurrence`, the `record` id, `opened`, `last`, `came_back`, `already_marked` and `recorded_earlier`. The record is looked up again when the plan is applied.

On a suggestion's row, a repeat that gets a row of its own is scored on that row. When the incident comes back and no new row is made (the plan's cooldown, or the repeat is counted on the row), the newest row of that incident and playbook is in a new occurrence: it has no `score`, is listed by `?unscored` and covered by a `where`, and says `returned_since_score` (how many returns since its last scored occurrence; at most 20 are kept, so 20 means 20 or more). A new mark is of that occurrence only and is counted next to the earlier ones, which keep theirs and are listed under `earlier_scores`. A later occurrence counts on the day it came back, and `would_haves` in the scorecard counts occurrences: the scored ones and the current one. A return nobody scored before the next one came is not counted apart. `unscored` is the same number in the scorecard and in the brief.

If the incident comes back between `plan` and `apply`, apply answers `conflict` and writes nothing: plan again. An earlier occurrence that has a mark can be corrected by naming it in `occurrence`; who wins within it is the same as for the current one. One that was not marked in its time cannot be marked afterwards. `earlier_scores` shows the newest 20; `earlier_scores_left_out` says how many more there are, and `earlier_occurrences_left_out` lists their numbers (up to 200, newest first) so that each can be named. `?scored` lists every row with any scored occurrence, so it can show a row whose `score` is null: it came back and this occurrence is not scored yet. A return from before Kora kept return times has none: a mark stored then keeps counting as it did and is taken for the occurrence the incident is in, until a return is recorded after it. Return times are saved, so a return stays to be scored after its closed incident leaves memory.

The Portal's `POST /api/v1/kora/score` takes the same `occurrence`. A mark that names none, on a row that came back and is not scored since, is refused ("this came back, reload"): the page may have been loaded before the return. The server cannot tell when it was loaded, so this is the only case refused.

Every mark stays in the history. Your newer mark replaces your older one; another agent's mark does not wash out a `wrong`: it counts until Flynn marks that occurrence or the same agent, in the same session, marks it again (the plan says `other_agents_wrongs_that_stay`). Within one occurrence Flynn's mark wins over every agent's, whoever marks last.

Proof is something to talk through with Flynn, never permission: going live is decided together with him, on the proof, and nothing reads it to change a mode or gate. A playbook and device are "ready to discuss" when there are at least 10 rows Flynn marked right (a row is one, however often it came back), none wrong (an agent's `wrong` counts, on any occurrence), over at least 14 days and on at least 3 different days. Agents' right marks show apart as `agents_only` progress and are not ready to discuss. Each applied plan leaves one comment on the Kora log ticket with the agent, session, door, plan digest, counts and verdicts.

## When it fails

- `invalid_argument`: no `verdict` or `note`, none or more than one of `target`, `targets`, `where`, an empty `where`, a bad day, or a key that is not listed, such as `by`.
- `not_found`: an id is not a counted would-have, or no row matches (rows already scored, and not back since, are left out).
- `too_many`: over 500 rows, or the agent's daily limit.
- `not_supported`: Kora is off, or the op is mixed with item ops, or sent to `apply` without a plan.
- `invalid_argument` also covers ops that cover the same row, and an `expect_rows` that is not the plan's `rows` (the plan stays for a retry).
- `plan_not_found`, `plan_expired`: plan again.
- A retry with the same `idempotency_key` gives the first result again (`replayed`). If the first call still runs, or the server stopped in the middle of it, the answer is `outcome: unknown` and says which: send it again a little later, or read the rows and plan again, with a new key, for what is not marked.
- The limit of that memory: the last 1000 applied keys are kept, and none from before this was added. A key that is no longer remembered is accepted again, also with a different plan, and by an item write unless the first apply left its comment on the log ticket. A retry with such a key gets `plan_not_found` after a restart, which says only that this call wrote nothing; read the rows to see what the first one did. While a key is remembered, also the key of an apply that was cut off, an item write with it is refused (`idempotency_key_reused`). A key file that cannot be read is moved to `score_keys.json.bad` and shown in [@kora](../registry/kora.md) health until that file is deleted.

## Example

```
{"op":"kora_score","where":{"playbook":"oom_kill","device":"DV-13","day":"2026-12-21"},"verdict":"right","note":"same fix by hand"}
```

## See also

- [kora_miss](../plan-op/kora_miss.md): record a miss she never saw
- [plan](../mcp-tool/plan.md): preview first
- [apply](../mcp-tool/apply.md): store the marks
