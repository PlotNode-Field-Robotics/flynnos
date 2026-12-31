---
id: handoff
kind: item-kind
summary: A note from one session to the next saying what to do, what is settled, what is left and what must hold
spec_hash: 15d9358459bacb91
---

# handoff

A handoff (`CP-n`, the same counter as checkpoints) is a note from one session to the next: what to do, what is settled, what is left and what must hold. Work should survive the end of a chat, so the next session reads one record and carries on. Use a `checkpoint` for a plain note of where things stand with nobody in particular to receive it.

## Fields

| Field | What goes in it |
|---|---|
| `objective` | Required. What the next session is to do, up to 300 characters. |
| `established` | What is settled: up to 20 texts of at most 200 characters |
| `remaining` | Required. What is left: up to 20 texts of at most 200 characters |
| `constraints` | What must hold: up to 20 texts |
| `claim` | The claim the work is under, up to 20 characters |
| `worktree` | Where the code is, up to 200 characters |
| `branch` | The branch, up to 120 characters |
| `cursor` | The marker to wake from, a whole number |
| `card_hash` | The orientation card it was written under, up to 16 characters |
| `receiver` | Required. Who it is for: `desk-a`, `code`, `next-chat` or `any`, up to 80 characters |
| `state` | `open` (the default), `accepted`, `expired`, `returned` or `closed` |
| `accepted_by` | The session that took it, up to 48 characters. `accept_handoff` sets it. |
| `item` | The ticket (`FT-n`) |
| `role` | `pm`, `builder`, `reviewer` or `research`, up to 40 characters |
| `model` | The model assigned, up to 80 characters |
| `paths` | Files it will touch: up to 20 of at most 200 characters, each relative to the repository: an exact path or a folder with everything under it (see below) |
| `devices` | Devices it will touch: up to 10 of at most 40 characters |
| `parent` | The session that issued it, up to 48 characters |
| `orders` | The issuer's orders: up to 5 texts of at most 200 characters |
| `understood` | What the taker understood, up to 300 characters |
| `result` | How it came out: `done`, `partial` or `none` |
| `returned` | Each line of `remaining`, answered: up to 30 of `{n, met, how, ref, why}`. `n` is the line, counted from 1: no higher than the number of lines in `remaining`, and each line at most once. `why` is required when `met` is false. `how` is `said`, `ran`, `seen` or `confirmed`. |

Every field after `accepted_by` makes a handoff a work order, and all of them are optional.

A path is exact, or ends with the two stars that mean the whole folder. No other pattern is taken, and neither is an absolute path or `..`:

```
"paths":["src/lib.rs","src/recall/**"]
```

Writing one takes one call, with no plan, because creating it touches nothing else.

## Taking it

`accept_handoff` is for the session that takes the handoff. It sets `state` to `accepted` and `accepted_by` to the session (or the agent name when there is no session). An `open` handoff is accepted. A work order (one with an `item`) that is `accepted` can be retaken once the session that has it holds no live claim and runs no job; any other is refused. FlynnOS never sets `expired` by itself. The brief shows an agent the open handoffs addressed to its name or to `any`, newest first, and stops showing one after the number of hours in the setting `flynnosd.records.handoff_expire_h` (72 by default).

## What stays fixed

These hold for every writer but the owner, whatever op the write comes from:

- A `closed` card does not change. A correction is a new card, or a reopen: set `state` to `open` and nothing else.
- `paths` and `devices` only ever narrow. Wider work is a new card.
- A line of `returned` says `confirmed` only when the owner wrote it.
- Once a session holds the card, only that session says how it came out.
- On a work order, no `update`, `for_each` or `undo` writes `state`, `accepted_by`, `understood`, `result`, `returned`, `parent`, `claim`, `cursor`, `card_hash` or `item`: `accept_handoff` and `return_work` do. The one exception is `state` set to `closed`, which on an accepted card is for the session that holds it.

## Example

```
{"op":"create","kind":"handoff","fields":{"objective":"Finish the importer","remaining":["the dry run","the docs"],"receiver":"any"}}
```

Then the next session takes it: `{"op":"accept_handoff","id":"CP-7"}`.

## See also

- [checkpoint](../item-kind/checkpoint.md): where things stand, with nobody to receive it
- [open_loop](../item-kind/open_loop.md): something owed that is not finished
- [accept_handoff](../plan-op/accept_handoff.md): take a handoff
