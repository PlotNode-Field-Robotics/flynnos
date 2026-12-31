---
id: accept_handoff
kind: plan-op
summary: Take over an open handoff, or a work order nobody is working
spec_hash: 15074479a9e05dbf
---

# accept_handoff

Says this session has taken a handoff. It stands for an `update` setting `state` to `accepted` and `accepted_by` to the session (or the agent name when there is no session), cut to 48 characters. Owner and agents.

A work order (a handoff with an `item`) that another session accepted can be retaken, once that session holds no live claim and has no job running. Then claim the ticket: the claim's generation moves on, so a claim the old session held is refused as `stale_generation`.

## What it needs

- `id`: the handoff, like `CP-7`.
- `understood`: optional, 1 to 300 characters: one line saying back what you understood. A retake without it removes the line the session before wrote.
- `expected_version`: optional.

## What comes back

An `update` of the handoff. Nothing is deleted when a handoff is accepted.

## When it fails

- `not_found`: `id` is not a live handoff.
- `illegal_state`: it is not `open`, and it is not a work order this session can retake. A plain handoff with no `item` is accepted only once. The message says when the session that has it still holds a claim or runs a job.
- `invalid_argument`: a bad `understood`, or an unknown property.

## Example

```json
{"op":"accept_handoff","id":"CP-7","understood":"The importer's dry run only; the docs stay."}
```

## See also

- [return_work](../plan-op/return_work.md): give a work order back
- [close_loop](../plan-op/close_loop.md): finish an open loop
- [brief](../mcp-tool/brief.md): shows open handoffs
