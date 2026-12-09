---
id: handoff
kind: item-kind
summary: item kind `handoff`
spec_hash: 9bf57a9b4e1251fe
---

# handoff

A handoff (`CP-n`, the same counter as checkpoints) is a note from one session to the next: what to do, what is settled, what is left and what must hold.

Fields: `objective`*, `established`, `remaining`, `constraints`, `claim`, `worktree`, `branch`, `cursor`, `card_hash`, `receiver` (a surface name, or `any`), `state` (open, accepted, expired; default open), `accepted_by`.

Example: `{"op":"create","kind":"handoff","fields":{"objective":"Finish the importer","receiver":"any"}}`

Why: work should survive the end of a chat; the next session reads one record and carries on.
