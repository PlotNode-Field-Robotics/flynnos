---
id: undepend
kind: plan-op
summary: plan/apply op `undepend` (projects plugin)
spec_hash: 53a73f485e5b11c4
---

# undepend

Removes a dependency between two stages.

`{"op":"undepend","stage":"ST-3","on":"ST-1"}`

It becomes `unlink` of the `needs` link. If the stage was waiting only on that one it shows ready again.

Why: dependencies change as the build is understood; removing one is one small op.
