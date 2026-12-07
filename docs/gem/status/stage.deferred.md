---
id: stage.deferred
kind: status
summary: status `deferred` of `stage`
spec_hash: f395af97ab288949
---

# stage.deferred

Parked on purpose, not abandoned. It does not count as done, so stages that need it keep waiting.

Examples:
- `{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"deferred"}}`

Why (F-041): the border colour of a stage box is its status, so each one means one thing.
