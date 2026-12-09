---
id: update
kind: plan-op
summary: plan/apply op `update`
spec_hash: bbc999a8f1d23b44
---

# update

Changes fields of one item you have read. Send the version you read (`expected_version`).

Examples:

- `{"op":"update","id":"FT-5","expected_version":"v:2","set":{"status":"doing"}}`
- Clear an optional field by setting it to `null`, or by listing it in `unset`: `{"op":"update","id":"FT-5","expected_version":"v:2","set":{"body":null}}`. A field the kind requires cannot be cleared.
- Moving a ticket off a waiting status also clears `waiting_on`, unless the same update sets or unsets it: `{"op":"update","id":"FT-5","expected_version":"v:3","set":{"status":"doing"}}` leaves it waiting on nothing.
- An item made earlier in the same plan has no version yet: name it by its handle and send none: `{"op":"update","id":"$t","set":{"body":"cause found"}}`. It may not be closed yet in that plan.

Why: a ticket that no longer waits should not still say what it waits on, and a plan should be able to finish what it just made.
