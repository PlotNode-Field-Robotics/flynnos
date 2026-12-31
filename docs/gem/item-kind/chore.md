---
id: chore
kind: item-kind
summary: A small everyday job with nothing to wait for, in four statuses
spec_hash: 898a15e38eee8989
---

# chore

A chore (`FT-n`) is a small everyday job that is quick to start and has no waiting step: clean the filters, check the tire pressure, feed the cat. Use a `task` when the job might have to wait for something, a `maintenance` ticket when it is upkeep of a thing you own, and an `errand` when it is a trip.

## Fields

A chore has only the fields every ticket has. Only `subject` is required. The fields are `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. A chore has no waiting status, so `waiting_on` has nothing to do here. `get @kinds` lists every kind with its statuses and extra fields.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Example

```
{"op":"create","kind":"chore","fields":{"subject":"Clean the filters","due":"2026-12-20"}}
```

You can also make one with a quick capture, which needs only a subject and goes in with no plan: `{"op":"capture","subject":"Clean the filters","kind":"chore"}`.

## See also

- [task](../item-kind/task.md): a job that may need to wait
- [maintenance](../item-kind/maintenance.md): upkeep of something you own
- [errand](../item-kind/errand.md): a trip or a stop to make
- [capture](../plan-op/capture.md): one cheap call to save a chore
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`todo` is not started. `doing` is work in progress. `done` and `skipped` are closed. Move between the two open statuses with `update`. Finish a chore with `close`, and bring it back with `reopen`, which puts it back at the status it had before the close, or the one you name. A closed chore cannot be changed until it is reopened.

### todo
<!-- gem: status/chore.todo | cbcec413ae5b929a -->

Not started. A new chore starts here. It is ready to pick up while nothing blocks it, nobody holds it and its `start` day has come.

### doing
<!-- gem: status/chore.doing | 7533999a7e5e7154 -->

Someone is doing it now. It counts as work in progress.

### done
<!-- gem: status/chore.done | bf0144e870913c7b -->

The job is finished, and the chore is closed. Use `close`, not `update`:

```
{"op":"close","id":"FT-31","expected_version":"v:2","reason":"filters cleaned"}
```

### skipped
<!-- gem: status/chore.skipped | 7838f3c49e743bea -->

Closed on purpose without doing it this time. Close into it by naming the status, or by giving a `resolution` of `wont_do`, `duplicate` or `obsolete`. With no `resolution`, the close is recorded as `wont_do`. A `duplicate` also needs a `duplicates` link to the chore it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-31","expected_version":"v:2","status":"skipped","reason":"the filters were replaced instead"}
```
