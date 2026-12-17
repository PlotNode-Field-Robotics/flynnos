# Checkpoint and handoff: reference

Rests on: RL-15, RL-28, RL-51, RL-72, F-060.4.

## Before you hand off

- Every PR you opened is linked from its ticket, and each ticket says its true state.
- Every spoken or implied "later" is an open loop.
- Decisions heard this session are recorded (`decision-round`).
- Claims are released or named in the handoff.
- Nothing in the handoff is a secret, a token, or private data.
- You can say in one line what the next session does first.

## Example checkpoint

`{"op":"create","kind":"checkpoint","fields":{"summary":"FT-123 reviewed; waiting on CI","done":["FT-123 PR opened"],"next":["merge after CI is green"],"blocked":[],"loops":["OL-4"],"by_kind":"written"}}`

## Example handoff

`{"op":"create","kind":"handoff","fields":{"objective":"Finish FT-123 and close it naming the PR","established":["F-058 decided","PR 7 open"],"remaining":["get one independent review","merge"],"constraints":["reviewer must not be the author (RL-69)"],"branch":"ft-123","receiver":"any"}}`

A handoff that nobody accepts expires; nothing is deleted when it does.
