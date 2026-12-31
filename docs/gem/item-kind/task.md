---
id: task
kind: item-kind
summary: One job to do, the everyday ticket, with the fields every ticket has and seven statuses
spec_hash: 703b655e0e42d97c
---

# task

A task (`FT-n`) is one job to do. It has no fields of its own, so it is the ticket to reach for when nothing more specific fits. For something broken use a `bug`, for a feature that ships as pull requests a `build`, for a goal made of many tickets an `epic`, and for a thought you may never act on an `idea`.

## Fields

A task has only the fields every ticket has. Only `subject` is required.

| Field | What goes in it |
|---|---|
| `subject` | One line, at most 80 characters. Put the rest in `body`. |
| `status` | One of the seven below. A new task starts at `backlog`. |
| `category` | A code from `@categories`: an area, or `area.sub`. Default `unsorted`. |
| `tags` | Up to 20 short labels. |
| `priority` | `none` (the default), `low`, `normal`, `high` or `urgent`. |
| `body` | The longer text, in Markdown, up to 65,536 characters. |
| `origin_note` | What sparked it, when that is not another ticket. Up to 500 characters. |
| `start` | The day it may begin. Before then it is not ready. |
| `planned` | When you mean to do it. |
| `due` | The hard deadline. Once it has passed, the task shows as overdue. |
| `waiting_on` | What it waits for, up to 80 characters. Needed while the status is `waiting`. |
| `known` | How the outcome is known: `{"how":"seen","ref":"..."}`. `how` is `said` (an agent says so), `ran` (FlynnOS ran a check), `seen` (somebody has seen it) or `confirmed` (Flynn says so). `ref` is optional, up to 200 characters. |

## Example

```
{"op":"create","kind":"task","fields":{"subject":"Fix the gate latch","priority":"high","due":"2026-12-20"}}
```

## See also

- [bug](../item-kind/bug.md): something broken
- [build](../item-kind/build.md): a feature with pull requests
- [epic](../item-kind/epic.md): a goal that holds other tickets
- [idea](../item-kind/idea.md): a thought saved for later
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`backlog` and `todo` are not started. `doing` is work in progress, and `review` is work done and waiting to be checked. `waiting` has stopped. `done` and `canceled` are closed. FlynnOS does not insist on an order: a small task can go straight from `backlog` to `done`. Change an open status with `update`. Finish a task with `close`, and bring it back with `reopen`, which puts it back at the status it had before the close (`todo` when it was `waiting`), or the open status you name.

### backlog
<!-- gem: status/task.backlog | d40ae8cffba064df -->

Known, but not planned yet. A new task starts here. Next: decide if it is worth doing, then move it to `todo`.

### todo
<!-- gem: status/task.todo | d71b4dfb9f837dd6 -->

Planned, and nobody has started it. A task is ready to pick up while it is `todo`, nothing blocks it, nobody holds it and its `start` day has come. A reopened task that was `waiting` before the close comes back here.

### doing
<!-- gem: status/task.doing | 3354a58e657b9074 -->

Someone is working on it now. It counts as work in progress.

### review
<!-- gem: status/task.review | c49b7367557b2da8 -->

The work is done and someone is checking it, as on a build or a bug. It counts as work in progress, so a bulk move of mixed tickets to review needs no sorting by kind.

### waiting
<!-- gem: status/task.waiting | 494cda467e55b005 -->

The task cannot move until something outside happens, such as a part arriving, the weather clearing or Flynn deciding. Name it in `waiting_on`. FlynnOS refuses a `waiting` task with an empty `waiting_on` (rule `TK-002`). One value is special: `owner` puts the task in the lane that needs Flynn, unless its `start` is still ahead (he put it off until then), or it only waits on an asked question, which is then the thing listed. Anything else is plain text, such as `part`, `weather` or `agent:<name>`.

```
{"op":"update","id":"FT-12","expected_version":"v:3","set":{"status":"waiting","waiting_on":"weather"}}
```

If it only waits for another ticket, skip this status and add a `blocks` link from that ticket. The task then shows as blocked until that ticket closes.

### done
<!-- gem: status/task.done | 818e57d645aaa2f3 -->

The job is finished, and the task is closed. Use `close`, not `update`:

```
{"op":"close","id":"FT-12","expected_version":"v:4","reason":"gate latch replaced"}
```

### canceled
<!-- gem: status/task.canceled | 05b45182c2408436 -->

Closed on purpose without doing it. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. A `duplicate` also needs a `duplicates` link to the task it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-12","expected_version":"v:4","resolution":"obsolete","reason":"the gate was removed"}
```
