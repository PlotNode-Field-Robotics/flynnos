---
id: count_prevented
kind: plan-op
summary: plan/apply op `count_prevented` (records plugin)
spec_hash: fbb151d2727e684a
---

# count_prevented

Count one more time a rule stopped a mistake: adds 1 to the rule's `prevented`.

`{"op":"count_prevented","id":"RL-12"}`

Anyone may count (agent or owner). It changes no part of what the rule says, so it never touches its confirmation.

Why: the count shows which rules earn their place and which are never needed.
