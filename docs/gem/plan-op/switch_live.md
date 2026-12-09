---
id: switch_live
kind: plan-op
summary: plan/apply op `switch_live` (records plugin)
spec_hash: bb27815e66bca690
---

# switch_live

Make a rule or an instruction live at the switch. The owner already confirmed it with `goes_live: on_switch`, so no owner is needed now, but a reason is.

`{"op":"switch_live","id":"RL-90","reason":"the nightly copy is writing the repo now"}`

It works only on a record that is `confirmed` and `on_switch`. Any other `state` change to `live` is the owner's alone (CLU `RC-001`), and a connector can never flip one.

Why: the owner's yes is given once, ahead of time; flipping the switch later is an operation, not a new decision.
