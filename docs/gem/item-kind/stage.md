---
id: stage
kind: item-kind
summary: One box of a project's roadmap, with a goal, exit requirements, and a status that includes waiting
spec_hash: 347fe100ccd6c553
---

# stage

A stage (`ST-n`) is one chunk of a project, with a goal and a way to know it is done. Stages sit in a project and can need each other, which makes the roadmap's order. Use a `step` for one piece of work inside a stage, and a `project` for the whole thing.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. Up to 80 characters. |
| `type` | `software` (the default), `hardware` or `firmware`: what the stage builds |
| `status` | One of the six below. A new stage starts at `in_design`. |
| `goal` | What the stage is for, in Markdown, up to 4096 characters |
| `exit` | The exit requirements: up to 30 texts of at most 300 characters. What must be true to call it done. |
| `effort` | A whole number from 1 to 1000. Its own weight, used only while it has no steps. With steps, their efforts add up instead. |
| `order` | A whole number up to 1,000,000: its place in the flow, left to right and then top to bottom. Default is its own number. |
| `blocked_note` | Why it is blocked, up to 300 characters |

Worked out on every read and never stored: `effective` (the stored status, or `waiting`), `progress` (0 to 1), `steps_done`, `steps_total`, `effort_total`, `needs` and `needed_by` (stages it needs, and stages that need it), `waiting_on` (the needed stages that are not `done`) and `steps`. A stage with no steps counts as all done or not done by its own status. Its parent must be a live project (rule `PJ-001`). A stage that still has live steps cannot be voided: void them in the same plan.

## Example

```
{"op":"create","kind":"stage","parent":"PJ-1","fields":{"name":"Chassis","type":"hardware","status":"ready","goal":"A frame that holds the motors","exit":["Frame bolted together","Motors fit"]}}
```

Make one stage wait for another with `depend`, which adds a `needs` link: `{"op":"depend","stage":"ST-2","on":"ST-1"}`.

## See also

- [project](../item-kind/project.md): the thing the stage belongs to
- [step](../item-kind/step.md): one piece of work in the stage
- [depend](../plan-op/depend.md): make one stage need another
- [needs](../guide/links.md): the link behind waiting

## Statuses

A stage has six stored statuses, and one more that is only shown. Change the stored status with `update`. There is no order you must follow. `waiting` is worked out, so `update` refuses it.

### in_design
<!-- gem: status/stage.in_design | b8b817579e019525 -->

Still being thought through. The goal and exit requirements may change. A new stage starts here.

### ready
<!-- gem: status/stage.ready | bea7bb0addbae27a -->

The design is settled and the stage can start. If a stage it needs is not `done`, it shows as `waiting` instead, and goes back to showing `ready` on its own when that stage is done.

```
{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"ready"}}
```

### in_progress
<!-- gem: status/stage.in_progress | 2f1f0f13e079c4f1 -->

Work has started. Only a `ready` stage can show as waiting, so this one stays `in_progress` even if a stage it needs is not done.

### blocked
<!-- gem: status/stage.blocked | f4e40d9f8925a4cd -->

Something outside the stage stops it. Say what in `blocked_note`. FlynnOS does not require the note.

```
{"op":"update","id":"ST-2","expected_version":"v:4","set":{"status":"blocked","blocked_note":"the motors are late"}}
```

### done
<!-- gem: status/stage.done | 285f82bbe5374c92 -->

The exit requirements are met. Set it by hand when the goal is truly reached: finishing every step does not set it. Stages that need this one stop waiting once it is `done`.

### deferred
<!-- gem: status/stage.deferred | f395af97ab288949 -->

Parked on purpose, not dropped. It is not `done`, so stages that need it keep waiting.

### waiting
<!-- gem: status/stage.waiting | 1189e02e631e11af -->

Shown, never stored. A `ready` stage with a needed stage that is not `done` reads as `waiting`, and `waiting_on` names the stages it is waiting for. Setting it yourself is refused, with the fix to set `ready` and add the need with `depend`.

```
{"op":"update","id":"ST-2","expected_version":"v:3","set":{"status":"waiting"}}
```
