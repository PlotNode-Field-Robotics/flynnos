---
id: retire
kind: plan-op
summary: plan/apply op `retire` (records plugin)
spec_hash: 43328e4f9ffc3dbe
---

# retire

Retire a rule or an instruction: it stops being served and the decision that retired it is recorded. Only the owner can.

`{"op":"retire","id":"RL-4","by":"F-069.3"}`

An agent that tries gets `not_permitted`, and so does a plain `update` that sets `state` to `retired` (CLU `RC-001`). A retired record needs `retired_by` (CLU `RC-005`); an agent cannot void, close or retype it either (CLU `RC-008`).

Why: a rule leaves the brief only by a decision Flynn made, never because an agent tidied up (F-061.1).
