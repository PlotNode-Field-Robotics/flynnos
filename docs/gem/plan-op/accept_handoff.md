---
id: accept_handoff
kind: plan-op
summary: Take over an open handoff
spec_hash: 15074479a9e05dbf
---

# accept_handoff

Says this session has taken a handoff. It stands for an `update` setting `state` to `accepted` and `accepted_by` to the session (or the agent name when there is no session), cut to 48 characters. Owner and agents.

## What it needs

- `id`: the handoff, like `CP-7`.
- `expected_version`: optional.

## What comes back

An `update` of the handoff. Nothing is deleted when a handoff is accepted.

## When it fails

- `not_found`: `id` is not a live handoff.
- `illegal_state`: it is not `open`, for example accepted already.
- `invalid_argument`: an unknown property.

## Example

```json
{"op":"accept_handoff","id":"CP-7"}
```

## See also

- [close_loop](../plan-op/close_loop.md): finish an open loop
- [brief](../mcp-tool/brief.md): shows open handoffs
