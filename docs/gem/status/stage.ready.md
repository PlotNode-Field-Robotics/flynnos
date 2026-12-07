---
id: stage.ready
kind: status
summary: status `ready` of `stage`
spec_hash: bea7bb0addbae27a
---

# stage.ready

The design is settled and the stage can start. If an earlier stage it needs is not done, it shows as `waiting` instead.

Examples:
- `{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"ready"}}`

Why (F-041): the border colour of a stage box is its status, so each one means one thing.
