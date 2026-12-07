---
id: stage.waiting
kind: status
summary: status `waiting` of `stage`
spec_hash: 1189e02e631e11af
---

# stage.waiting

Shown only, never stored. A `ready` stage with an earlier stage (a `needs` link) that is not `done` shows as waiting; it turns ready by itself when that stage is done.

Examples:
- `{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"waiting"}}` is refused: waiting is never stored.

Why (F-041): the border colour of a stage box is its status, so each one means one thing.
