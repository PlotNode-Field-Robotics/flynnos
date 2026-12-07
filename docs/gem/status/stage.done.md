---
id: stage.done
kind: status
summary: status `done` of `stage`
spec_hash: 285f82bbe5374c92
---

# stage.done

The exit requirements are met. Stages that need this one stop waiting. Set it by hand when the goal is truly reached.

Examples:
- `{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"done"}}`

Why (F-041): the border colour of a stage box is its status, so each one means one thing.
