---
id: kora_miss
kind: plan-op
summary: Record a problem Kora missed, with no incident behind it, as an agent's mark
spec_hash: c9ad3616e6f4c0f6
---

# kora_miss

Records something that went wrong on a device that Kora never saw, with the device, the time and what happened. It needs no incident. The record is an agent's mark with your agent name and the door you came through.

## What it needs

- `device` (required for a new record): the device id, like `DV-13`.
- `time` or `time_ms` (required for a new record): when it happened, UTC like `2026-12-21 09:30`, or milliseconds since 1970. Not in the future and not older than a year.
- `what` (required): what happened and how it was fixed, up to 500 characters.
- `playbook`: the playbook that should have caught it, if there is one.
- `template`: for a line of the unexplained-errors digest (`get @kora/unexplained`), the row's `fingerprint`. A digest row is not an incident, so send its device, this template and the row's `last_ms` as `time_ms`. For a problem nobody logged at all, leave it out and say what happened.
- `id`: a `miss-...` record to correct. Its device, time and playbook stay unless you send new ones.
- `ns`: `real` (default) or `lab`.

No other key is allowed. `what` is run through the log scrubber and shows as an agent's note, not device logs. An agent may write 50 missed records in 24 hours. The same device, minute, template and words are the same record, so sending it twice stores it once. It goes alone in its plan (or beside `kora_score`), and needs `plan` first.

## What comes back

`plan` shows the record: its `id`, the device, the time, `correction` and `already_recorded`. `apply` stores it. A record counts as `missed` on the day it happened, under its playbook, and shows apart as an agent's. To withdraw a record that was not a miss, send its `miss-...` id to [kora_score](../plan-op/kora_score.md) with verdict `noise`. Every earlier version stays in the history.

## When it fails

- `invalid_argument`: a missing field, a time that is not UTC text or milliseconds, in the future or over a year old, or an unlisted key.
- `not_found`: the `id` is not a missed record.
- `not_supported`: Kora is off, or the op is mixed with item ops.
- `plan_not_found`, `plan_expired`: plan again.

## Example

```
{"op":"kora_miss","device":"DV-13","time":"2026-12-21 09:30","what":"the fan stopped and a reboot fixed it","playbook":"fan_stopped"}
```

## See also

- [kora_score](../plan-op/kora_score.md): score her suggestions
- [plan](../mcp-tool/plan.md): preview first
