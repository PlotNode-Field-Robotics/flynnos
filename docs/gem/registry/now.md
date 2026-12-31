---
id: @now
kind: registry
summary: Who is doing what and what is waiting, on one board
spec_hash: 539f2d798ae22e87
---

# @now

One board of the work under way, what each piece waits for, and what waits on Flynn. The Portal and the lead's wake pack read the same board.

## What comes back

`get {"ids":["@now"]}` gives:

- `waiting_on_you`: `count`, `frees` and `rows`. A row is `{item, title, frees}`: an open question, or a ticket that waits on Flynn with no question. `frees` is how many open tickets the answer lets move; the top `frees` counts each ticket once. The row that frees most is first.
- `rows`: `session`, `work`, `item`, `title`, `role`, `model`, `state`, `wait`, `red`, `last_write_ms`, `holds`. There is one for each work order still out, one for each other session that holds a claim, and one for each ticket under way (`doing`, `fixing`, `researching`) that neither covers. A ticket with a met wait and no holder has one too. Red rows are first.
- `at_ms`: when the board was read.
- `rows_left_out`: only when the answer was too long, how many rows were cut from the end.

`state` is `doing`, `idle`, `returned` or `not accepted`, or `accepted` on a server that keeps no sessions. A session is idle when it has made no call for 30 minutes. `last_write_ms` is `null` when its session wrote nothing in the last 7 days.

`wait` is `null` or `{on, ref, then, since_ms, met}`, see [release](../mcp-tool/release.md). `met` is `null` when FlynnOS cannot tell. A wait may also come from the ledger: an open question, `waiting_on`, a blocking ticket, or a `WAKE:` line.

## When a row is red

- its wait is already met; or
- its ticket is under way, it waits for nothing, and nobody live is on it. A work order not yet accepted counts as worked on for 30 minutes.

A wait FlynnOS cannot judge is never red.

## What is left out

People are never named (RL-53). An item of a hidden kind, a voided one, or one with no title its kind allows to be shown is not named or counted, and its rows are dropped.

## Example

```
get {"ids": ["@now"]}
```

## See also

- [release](../mcp-tool/release.md): say what the work waits for
