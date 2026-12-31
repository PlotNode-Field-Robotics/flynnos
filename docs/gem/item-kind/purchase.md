---
id: purchase
kind: item-kind
summary: Something to buy, followed from the wish to the box on the doorstep
spec_hash: c274e47b95f9f4ab
---

# purchase

A purchase (`FT-n`) is something you want to buy, followed from the wish to the day it arrives. It keeps the vendor, the price, the link and how many. Use an `errand` when the point is a trip, and a `task` when the job is not buying.

## Fields

Besides the fields every ticket has, a purchase has four:

| Field | What goes in it |
|---|---|
| `vendor` | Where it is bought from, at most 100 characters |
| `cost` | The price, as `{"amount":"18.99","currency":"USD"}`. The amount is text with the decimals of the currency. |
| `url` | The product page, at most 2000 characters |
| `qty` | How many, a whole number from 1 to 9999 |

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. Only `subject` is required.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Example

```
{"op":"create","kind":"purchase","fields":{"subject":"Spare fuses","qty":4,"vendor":"Example Electronics","cost":{"amount":"18.99","currency":"USD"}}}
```

## See also

- [errand](../item-kind/errand.md): a trip to make
- [task](../item-kind/task.md): a job that is not buying
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`wanted` is not started. `researching` is work in progress. `ordered` has stopped, waiting for delivery. `received` and `canceled` are closed. A purchase has no `todo` status. Move between open statuses with `update`. Finish it with `close`, and bring it back with `reopen`, which puts it back at the status it had before the close (`wanted` when it was `ordered`), or the one you name.

### wanted
<!-- gem: status/purchase.wanted | 9f643a7de20e181f -->

You want it, and nothing has been looked into yet. A new purchase starts here, and a reopened one that was `ordered` comes back here.

### researching
<!-- gem: status/purchase.researching | cf1207c90b348c7c -->

Someone is comparing vendors and prices. It counts as work in progress. Put what you find in `vendor`, `cost` and `url`.

### ordered
<!-- gem: status/purchase.ordered | a4db987450c2fe04 -->

The order is placed and you are waiting for it to arrive. Because `ordered` is a waiting status, FlynnOS needs `waiting_on` with it, or it refuses the change (rule `TK-002`). Use `part`, `weather`, `owner`, `agent:<name>` or a short note.

```
{"op":"update","id":"FT-60","expected_version":"v:3","set":{"status":"ordered","waiting_on":"delivery"}}
```

### received
<!-- gem: status/purchase.received | 6c5e11c552aa6a9c -->

It arrived, and the purchase is closed. Use `close`, not `update`:

```
{"op":"close","id":"FT-60","expected_version":"v:4","reason":"arrived and checked"}
```

### canceled
<!-- gem: status/purchase.canceled | 82b95130371c9bf6 -->

Closed on purpose without buying it, or the order was called off. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. With none, it is recorded as `wont_do`. A `duplicate` also needs a `duplicates` link to the purchase it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-60","expected_version":"v:4","resolution":"duplicate","reason":"same order as FT-58"}
```
