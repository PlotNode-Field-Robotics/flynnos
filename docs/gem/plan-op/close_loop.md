---
id: close_loop
kind: plan-op
summary: Close an open loop (a thing owed)
spec_hash: 8eb7aa18fc2d201a
---

# close_loop

Closes an open loop, with an optional note on how it ended. It stands for an `update` setting `state` to `closed`. Owner and agents.

## What it needs

- `id`: the loop, like `OL-3`.
- `note`: optional, 1 to 300 characters, kept as `closed_note`.
- `expected_version`: optional.

## What comes back

An `update` of the loop. What is still owed is whatever the brief still shows.

## When it fails

- `not_found`: `id` is not a live open loop.
- `illegal_state`: it is not `open`.
- `invalid_argument`: a bad `note`, or an unknown property.

## Example

```json
{"op":"close_loop","id":"OL-3","note":"sent and acknowledged"}
```

## See also

- [accept_handoff](../plan-op/accept_handoff.md): take over a handoff
- [brief](../mcp-tool/brief.md): shows open loops
