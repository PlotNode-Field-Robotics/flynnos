---
id: checkpoint
kind: item-kind
summary: item kind `checkpoint`
spec_hash: 48ca22f805e50506
---

# checkpoint

A checkpoint (`CP-n`) is a short note of where a piece of work stands: what is done, decided, next and stuck. It is append-only: a checkpoint is written once and never edited. It shares its counter with handoffs.

Fields: `project`, `summary`* (one line), `done`, `decided` (decision ids), `next`, `blocked`, `loops` (open loop ids), `from_m` and `to_m` (the range of markers it covers), `session`, `by_kind` (written, or mechanical when a service wrote it).

Example: `{"op":"create","kind":"checkpoint","fields":{"summary":"Records declared","done":["schemas"],"by_kind":"written"}}`

Why: a new session can pick up from the last checkpoint instead of reading everything again.
