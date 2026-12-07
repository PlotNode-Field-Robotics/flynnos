---
id: stage.blocked
kind: status
summary: status `blocked` of `stage`
spec_hash: f4e40d9f8925a4cd
---

# stage.blocked

Something outside the stage stops it; say what in `blocked_note`. Drawn red.

Examples:
- `{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"blocked"}}`

Why (F-041): the border colour of a stage box is its status, so each one means one thing.
