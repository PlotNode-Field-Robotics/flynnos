---
id: close_loop
kind: plan-op
summary: plan/apply op `close_loop` (records plugin)
spec_hash: 8eb7aa18fc2d201a
---

# close_loop

Close an open loop (a thing owed), with an optional note on how it ended.

`{"op":"close_loop","id":"OL-3","note":"sent and acknowledged"}`

Only an `open` loop closes. The note is 1 to 300 characters.

Why: loops are closed on purpose, so what is still owed is always what the brief shows.
