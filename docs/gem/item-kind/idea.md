---
id: idea
kind: item-kind
summary: A thought saved in one line so it is not lost, to be explored, parked, or turned into real work
spec_hash: 0f180ceae094e0fc
---

# idea

An idea (`FT-n`) is a thought saved before you know if it is worth doing. It costs one line to make, which is why it is the kind a quick `capture` creates, in the Portal as well. When an idea turns into work, make a `task`, `build` or `bug` for that work and close the idea.

## Fields

An idea has only the fields every ticket has, with one difference: its `body` holds at most 4,096 characters, where other kinds allow 65,536. Only `subject` (one line, at most 80 characters) is required. The others are `status`, `category`, `tags`, `priority`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. [task](../item-kind/task.md) explains each.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

An idea cannot be the parent of other tickets. It can sit under an epic.

## Example

```
{"op":"capture","subject":"Shed light on a timer"}
{"op":"create","kind":"idea","fields":{"subject":"Rain barrel for the shed","body":"Roof water, for the garden."}}
```

## Why

A thought you cannot save in one step is a thought you lose. Ideas also rank below other work of the same urgency in Next up, so a pile of them does not bury the jobs that matter.

## See also

- [task](../item-kind/task.md): the fields every ticket has
- [epic](../item-kind/epic.md): a goal an idea can sit under
- [capture](../plan-op/capture.md): the quick way to make one
- [close](../plan-op/close.md): how to finish an idea

## Statuses

`new` has not been looked at. `exploring` is being worked out. `parked` has stopped. `promoted` and `dropped` are closed. FlynnOS does not insist on an order. An idea closes with `close`: resolution `done` (or none) makes it `promoted`, and `wont_do`, `duplicate` or `obsolete` make it `dropped`. A reopened idea gets back the status it had before the close, or `new` when it was `parked`.

### new
<!-- gem: status/idea.new | 62f270160b8dc5f6 -->

Saved, and nobody has thought about it yet. Every idea starts here. Next: look at it and decide whether to explore it, park it or drop it.

### exploring
<!-- gem: status/idea.exploring | 84bf04d79c3408b3 -->

Someone is working out if and how to do it. It counts as work in progress.

### parked
<!-- gem: status/idea.parked | 3a81cbf750d2d26c -->

A good idea for another day. Parking needs `waiting_on`, like any waiting status, so say what would bring it back: `owner`, `part`, `weather`, `agent:<name>` or a short note. Without it FlynnOS refuses the change (rule `TK-002`). A parked idea is never in the lane that needs Flynn, even when `waiting_on` is `owner`: it is put off, so there is nothing for him to do now. A plan that parks an idea on him warns (`parked_not_waiting`): write `waiting_on` as what would bring it back, such as `later: after the roof is done`.

```
{"op":"update","id":"FT-31","expected_version":"v:2","set":{"status":"parked","waiting_on":"after the roof is done"}}
```

### promoted
<!-- gem: status/idea.promoted | 4d33105a769f5352 -->

It became real work, and the idea is closed. Make the ticket for that work, link the two with `sparked`, then close the idea:

```
{"op":"link","from":"FT-31","type":"sparked","to":"FT-45"}
{"op":"close","id":"FT-31","expected_version":"v:3","resolution":"done"}
```

### dropped
<!-- gem: status/idea.dropped | 27375c7af5004752 -->

Closed on purpose, and not worth doing. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. A `duplicate` also needs a `duplicates` link to the idea it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-31","expected_version":"v:3","resolution":"wont_do","reason":"the shed has no power"}
```
