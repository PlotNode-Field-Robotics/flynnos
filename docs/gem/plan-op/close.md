---
id: close
kind: plan-op
summary: plan/apply op `close`
spec_hash: 3917d6c043e8b2cf
---

# close

Finishes an item (done, or canceled with a resolution). Send the version you read.

Examples:

- `{"op":"close","id":"FT-5","expected_version":"v:4"}`
- `{"op":"close","id":"FT-5","expected_version":"v:4","resolution":"wont_do"}`
- An item made earlier in the same plan: `{"op":"close","id":"$t","resolution":"done"}` with no version. Later ops in the plan may not update or close it again (a tag is fine).

A ticket that was waiting also loses its `waiting_on`, since a closed ticket waits on nothing.

Why: closing is one step, and so is making an already-finished item.
