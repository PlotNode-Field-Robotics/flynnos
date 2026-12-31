---
id: errand
kind: item-kind
summary: A trip or a stop to make, which is either done or not
spec_hash: afd84d6ccd21883b
---

# errand

An errand (`FT-n`) is a trip or a stop to make: pick up the order, drop off the tire, post the parcel. It has the shortest list of statuses, because a trip is either made or it is not. Use a `purchase` when the point is to buy something and follow it from wish to delivery, and a `task` when the job has steps or can wait.

## Fields

An errand has only the fields every ticket has. Only `subject` is required. The fields are `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. Put the day you mean to go in `planned`, and the hard deadline in `due`. An errand has no waiting status, so `waiting_on` has nothing to do here.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Example

```
{"op":"create","kind":"errand","fields":{"subject":"Pick up the order","planned":"2026-12-18"}}
```

## See also

- [purchase](../item-kind/purchase.md): something to buy, from wish to delivery
- [task](../item-kind/task.md): a job that has steps or can wait
- [close](../plan-op/close.md): how to finish a ticket
- [reopen](../plan-op/reopen.md): bring a closed ticket back

## Statuses

`todo` is not started. `done` and `canceled` are closed. There is no status in between, so an errand is finished with `close`, not `update`. `reopen` brings a closed errand back to `todo`.

### todo
<!-- gem: status/errand.todo | 94c14d0cf6999d1b -->

Still to do. A new errand starts here. It is ready to pick up while nothing blocks it, nobody holds it and its `start` day has come.

### done
<!-- gem: status/errand.done | b1f3c016487c08fa -->

The trip was made, and the errand is closed.

```
{"op":"close","id":"FT-40","expected_version":"v:1","reason":"picked up"}
```

### canceled
<!-- gem: status/errand.canceled | a8d65c1ebed2ea7c -->

Closed on purpose without making the trip. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. With none, it is recorded as `wont_do`. A `duplicate` also needs a `duplicates` link to the errand it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-40","expected_version":"v:1","resolution":"obsolete","reason":"the shop delivered it"}
```
