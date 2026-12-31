---
id: epic
kind: item-kind
summary: A big goal that holds other tickets, with a goal line and a done-when checklist
spec_hash: 24a9ad0e339b4e48
---

# epic

An epic (`FT-n`) is a goal too big for one ticket. The tickets that make it up sit under it, so you can see the whole piece of work in one place. Use an epic when you can name the goal and expect several tasks, builds or bugs to reach it. For a single job use a `task`.

## Fields

An epic has three fields of its own, besides the fields every ticket has:

| Field | What goes in it |
|---|---|
| `goal` | What the epic is for, in a sentence. Up to 500 characters. |
| `orders` | Orders for this push, meant for everyone working under the epic: up to 5 texts of at most 200 characters. |
| `acceptance` | A checklist of what must be true when it is done. Up to 30 entries, each `{"text":"...","done":false}` with text up to 200 characters. |

An entry may also carry `check` (how FlynnOS could tell: `merged`, `live`, `ci_green:<n>` or `kora_quiet:<kind>:<days>`, with `n` and `days` from 1 to 999), `due` (a date), `how` (`said`, `ran`, `seen` or `confirmed`) and `ref` (up to 200 characters). All four are optional.

The shared fields are `subject`* (one line, at most 80 characters), `status`, `category`, `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. [task](../item-kind/task.md) explains each. Only `subject` is required.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Putting tickets under an epic

Give a ticket its epic when you make it, with `parent`. Move an existing ticket with `move`. In the Portal, use Parent epic on the New ticket form, or Set parent epic on the ticket's Links tab; a closed ticket cannot be moved. The Tickets list shows each epic as a heading with its tickets below, and the tickets with no epic under No epic.

## Example

```
{"op":"create","kind":"epic","fields":{"subject":"Solar shed","goal":"Power the shed from the sun","acceptance":[{"text":"Panels on the roof","done":false},{"text":"Lights run on battery","done":false}]}}
```

```
{"op":"create","kind":"task","fields":{"subject":"Mount the panels"},"parent":"FT-40"}
```

## What can go wrong

Closing an epic does not close what is under it. The plan warns that the tickets stay open, and they stay under the epic. An epic that still has open tickets under it is also left out of Next up on the Work screen: its tickets are what to do next.

## See also

- [task](../item-kind/task.md): the fields every ticket has
- [build](../item-kind/build.md): work with a finish line
- [idea](../item-kind/idea.md): a thought, which can sit under an epic but never holds one
- [move](../plan-op/move.md): put a ticket under an epic
- [Work](../web-screen/work.md): where open work is listed

## Statuses

`backlog` and `todo` are not started. `active` is work in progress. `done` and `canceled` are closed. FlynnOS does not insist on an order. There is no `waiting` status: when an epic is stuck, link what blocks it with `blocks`. Finish an epic with `close`, and `reopen` brings it back to the status it had before the close, or the open status you name.

### backlog
<!-- gem: status/epic.backlog | cda6b7618b78c139 -->

A goal worth having, with no plan yet. A new epic starts here. Next: say what done looks like in `acceptance`, then move it to `todo`.

### todo
<!-- gem: status/epic.todo | 017c10ef70deb86c -->

Planned, and its tickets have not started.

### active
<!-- gem: status/epic.active | 8c9579a12e788213 -->

Work under it is going on. It counts as work in progress.

### done
<!-- gem: status/epic.done | 9da93dee33842b61 -->

The goal is reached, and the epic is closed. Use `close`, not `update`:

```
{"op":"close","id":"FT-40","expected_version":"v:6","reason":"the shed runs on solar"}
```

### canceled
<!-- gem: status/epic.canceled | 9780e2c94b196e22 -->

Closed on purpose without reaching the goal. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. A `duplicate` also needs a `duplicates` link to the epic it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-40","expected_version":"v:6","resolution":"wont_do","reason":"the shed is being sold"}
```
