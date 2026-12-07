---
id: stage
kind: item-kind
summary: item kind `stage`
spec_hash: 347fe100ccd6c553
---

# stage

A stage (`ST-n`) is one box of the roadmap flow chart: a chunk of the build with a goal and a way to know it is done. Its parent is its project.

Fields: `name`, `type` (software, hardware or firmware: the box's shape), `status` (in_design, ready, in_progress, blocked, done, deferred; default in_design), `goal`, `exit` (the exit requirements, a list), `effort` (its own weight, used only while it has no steps), `order` (place in the flow; default its number) and `blocked_note` (why it is blocked).

Computed: `effective` (the stored status, or `waiting`), `progress`, `steps_done`, `steps_total`, `effort_total`, `needs`, `needed_by`, `waiting_on` and `steps`. `waiting` is never stored: a `ready` stage with an earlier stage (a `needs` link) that is not `done` shows as waiting, and the moment that stage is done it shows ready again, with no write.

Examples:
- `{"op":"create","kind":"stage","parent":"PJ-1","fields":{"name":"Chassis","type":"hardware","status":"ready","goal":"A frame that holds the motors","exit":["Frame bolted together","Motors fit"]}}`
- `{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"in_progress"}}`
- `{"op":"void","id":"ST-2","expected_version":"v:3"}` deletes it (its steps go in the same plan, rule PJ-001).

Why (F-041): one word for the unit of the roadmap, with status you can trust because the waiting part is worked out, not typed.
