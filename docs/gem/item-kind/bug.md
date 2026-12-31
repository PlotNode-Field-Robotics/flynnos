---
id: bug
kind: item-kind
summary: Something that does not work as it should, with the steps to make it happen
spec_hash: 39b649cda30f6250
---

# bug

Use a bug (`FT-n`) when something is broken. For a new thing you want, use a `build`. For a job to do, use a `task`.

## Fields

Besides the fields every ticket has, a bug has three:

| Field | What goes in it |
|---|---|
| `severity` | How bad it is: `low`, `normal`, `high` or `critical` |
| `repro` | The steps that make it happen |
| `repo` | The code project it belongs to |

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. Only `subject` is required.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Example

```
{"op":"create","kind":"bug","fields":{"subject":"Gauge reads zero","severity":"high","repro":"Unplug the sensor, then plug it back in."}}
```

## Why

Two things make a bug quick to fix: steps that make it happen again, and a way to say how bad it is. No other kind has `repro` or `severity`.

## See also

- [task](../item-kind/task.md): a job to do
- [build](../item-kind/build.md): something new to make
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`new` and `confirmed` are not started. `fixing` and `review` are work in progress. `waiting` has stopped. `fixed` and `wont_fix` are closed. FlynnOS does not insist on an order: a small bug can go straight from `new` to `fixed`.

### new
<!-- gem: status/bug.new | 781acfa14593ea6d -->

Reported, and nobody has checked it yet. A new bug starts here unless you say otherwise. Next: try the steps in `repro` and see if it really happens.

### confirmed
<!-- gem: status/bug.confirmed | 5e63e116b1ffe1de -->

Someone has seen it happen, and the steps are good. Nobody is fixing it yet. A closed bug that is reopened comes back here when it was waiting before the close; otherwise it gets back the status it had.

### fixing
<!-- gem: status/bug.fixing | 122a83e8f3724659 -->

Someone is working on the fix now. It counts as work in progress.

### review
<!-- gem: status/bug.review | 3426fb259f3c12c9 -->

The fix is made and is being checked. It still counts as work in progress: the bug is open until the fix is proven.

### waiting
<!-- gem: status/bug.waiting | 69a596b5a4725dbf -->

Work has stopped because of something outside. Say what in `waiting_on`: `owner` (Flynn), `part`, `weather`, `agent:<name>` or a short note. Without it FlynnOS refuses the change (rule `TK-002`).

```
{"op":"update","id":"FT-12","expected_version":"v:3","set":{"status":"waiting","waiting_on":"part"}}
```

`waiting_on: owner` puts the bug in the group that needs Flynn, unless its `start` is still ahead (he put it off until then), or it only waits on an asked question, which is then the thing listed. A bug that only waits for another ticket does not need this status: add a `blocks` link from that ticket, and the bug shows as blocked until that ticket is closed.

### fixed
<!-- gem: status/bug.fixed | 301f12ce999fa88d -->

The fix works, and the bug is closed. Use `close`, not `update`:

```
{"op":"close","id":"FT-12","expected_version":"v:4","reason":"fixed in the 12 December build"}
```

### wont_fix
<!-- gem: status/bug.wont_fix | 3bf0544f2a8896f5 -->

Closed on purpose without a fix. Say so with `resolution`: `wont_do`, `duplicate` or `obsolete`. The reason is for whoever finds the bug again later.

```
{"op":"close","id":"FT-12","expected_version":"v:4","resolution":"wont_do","reason":"the old sensor is being replaced"}
```

A `duplicate` also needs a link to the bug it repeats, in the same plan. Without it FlynnOS refuses the close (rule `TK-006`).

```
{"op":"link","from":"FT-12","type":"duplicates","to":"FT-9"}
{"op":"close","id":"FT-12","expected_version":"v:4","resolution":"duplicate","reason":"same as FT-9"}
```
