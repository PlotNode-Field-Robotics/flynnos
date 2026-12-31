---
id: checkpoint
kind: item-kind
summary: A short note of where a piece of work stands, written once and never edited
spec_hash: 48ca22f805e50506
---

# checkpoint

A checkpoint (`CP-n`) is a short note of where a piece of work stands: what is done, what was decided, what comes next and what is stuck. It is written once and never edited, so a new session can pick up from the last one instead of reading everything again. Agents do not write checkpoints (RL-93): the ticket holds where work stands. Use a `handoff` to give work to a specific next session, and a `status_update` for a short dated note meant for Flynn. A checkpoint shares its number counter with handoffs.

## Fields

| Field | What goes in it |
|---|---|
| `project` | The project it is about, like `PJ-1` |
| `summary` | Required. One line, up to 300 characters. |
| `done` | What was finished: up to 20 texts of at most 200 characters |
| `decided` | The decisions made: up to 20 texts, usually decision ids |
| `next` | What comes next: up to 20 texts |
| `blocked` | What is stuck, and on what: up to 20 texts |
| `loops` | Open loop ids that go with it: up to 20 ids of at most 20 characters |
| `from_m`, `to_m` | The first and last marker of the changes it covers, as whole numbers |
| `session` | The session that wrote it, up to 48 characters |
| `by_kind` | `written` (by an agent or a person) or `mechanical` (by a service) |

## Never changed

A checkpoint is never changed after it is written (rule `RC-014`). Nobody can edit or close it. Its own writer may void it within the 15-minute undo window, and the owner may void it any time; a voided checkpoint no longer shows on the card. To correct one, write a new checkpoint. Because of this, FlynnOS takes a new checkpoint with `apply` and no plan: nothing can clash with it.

## Example

```
{"op":"create","kind":"checkpoint","fields":{"project":"PJ-1","summary":"Records declared","done":["schemas"],"next":["rules"],"by_kind":"written"}}
```

## See also

- [handoff](../item-kind/handoff.md): work passed to the next session
- [status_update](../item-kind/status_update.md): a dated note for Flynn
- [open_loop](../item-kind/open_loop.md): something owed that is not finished
- [project](../item-kind/project.md): the thing a checkpoint can be about
