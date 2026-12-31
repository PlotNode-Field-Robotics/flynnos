---
id: maintenance
kind: item-kind
summary: Upkeep of something you own, tied to that asset, with a status for waiting on parts
spec_hash: 91ee44051833ddfe
---

# maintenance

A maintenance ticket (`FT-n`) is upkeep of one of your assets: change the oil, replace a filter, inspect the roof. It must point at the asset it is about, and it has a status for waiting on parts. Use a `chore` for a small job that is not about one asset, and a `task` for anything else.

## Fields

Besides the fields every ticket has, a maintenance ticket has two:

| Field | What goes in it |
|---|---|
| `parts` | The parts it needs, as a list of up to 30 short texts of at most 200 characters each |
| `cost` | What it cost, as `{"amount":"42.50","currency":"USD"}`. The amount is text with the decimals of the currency. |

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. Only `subject` is required.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

The link to the asset is not a field. Add an `about` link to an `AS-n` asset when you create the ticket, or beside an update. FlynnOS refuses a new or changed maintenance ticket without one (rule `TK-003`). A ticket that is already closed is not checked.

## Example

```
{"op":"create","kind":"maintenance","fields":{"subject":"Change the oil","parts":["oil filter"]},"links":[{"type":"about","to":"AS-3"}]}
```

## See also

- [asset](../item-kind/asset.md): the thing the upkeep is about
- [chore](../item-kind/chore.md): a small job that is not about one asset
- [task](../item-kind/task.md): any other job
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`todo` and `scheduled` are not started. `doing` is work in progress. `waiting_parts` has stopped. `done` and `skipped` are closed. Move between open statuses with `update`. Finish with `close`, and bring it back with `reopen`, which puts it back at the status it had before the close (`todo` when it was `waiting_parts`), or the one you name.

### todo
<!-- gem: status/maintenance.todo | 7383521b8abd1325 -->

Known and wanted, with no date yet. A new maintenance ticket starts here, and a reopened one that was `waiting_parts` comes back here. It is ready to pick up while nothing blocks it, nobody holds it and its `start` day has come.

### scheduled
<!-- gem: status/maintenance.scheduled | cb99ea727ef05c04 -->

A time is set for it. Put the day in `planned`. FlynnOS does not make you set a date, and it treats this status like `todo` when it works out what is ready.

### doing
<!-- gem: status/maintenance.doing | a6493468feb6c72d -->

Someone is working on it now. It counts as work in progress.

### waiting_parts
<!-- gem: status/maintenance.waiting_parts | d393c97995952437 -->

Work has stopped until something arrives or someone answers. Say what in `waiting_on`: `owner` (Flynn), `part`, `weather`, `agent:<name>` or a short note. Without it FlynnOS refuses the change (rule `TK-002`). Name the parts in `parts`.

```
{"op":"update","id":"FT-52","expected_version":"v:3","set":{"status":"waiting_parts","waiting_on":"part"}}
```

This is also the status an `ask` gives a maintenance ticket it is about, with `waiting_on` set to `owner`.

### done
<!-- gem: status/maintenance.done | 3aecf2094a238bc8 -->

The upkeep is finished, and the ticket is closed. Use `close`, not `update`. Record what it cost in `cost`.

```
{"op":"close","id":"FT-52","expected_version":"v:4","reason":"oil and filter changed"}
```

### skipped
<!-- gem: status/maintenance.skipped | 67b09f887e7c79bc -->

Closed on purpose without doing it. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. With none, it is recorded as `wont_do`. A `duplicate` also needs a `duplicates` link to the ticket it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-52","expected_version":"v:4","status":"skipped","reason":"the truck was sold"}
```
