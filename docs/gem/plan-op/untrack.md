---
id: untrack
kind: plan-op
summary: plan/apply op `untrack` (projects plugin)
spec_hash: 860178ae92df950d
---

# untrack

Stops a step tracking an item.

`{"op":"untrack","step":"SP-3","item":"FT-87"}`

It becomes `unlink` of the `tracks` link. A step left tracking no ticket is finished by its own `done` flag again.

Why: a step can be re-pointed at a different ticket without losing history (the link record stays).
