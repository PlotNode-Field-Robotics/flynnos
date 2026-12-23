---
id: step
kind: item-kind
summary: One piece of work inside a stage, done when the tickets it tracks are closed
spec_hash: 7872330b7d1d1109
---

# step

A step (`SP-n`) is one piece of work inside a stage. It usually tracks a real ticket, so progress comes from the work that is done and not from a number someone types. Use a `stage` for a whole chunk of the roadmap, and a ticket for the work itself.

## Fields

| Field | What goes in it |
|---|---|
| `text` | Required. What to do, up to 200 characters. |
| `effort` | A whole number from 1 to 1000: its weight in the stage's progress. Default is 1. |
| `done` | A hand-set flag for a step that tracks no ticket or epic. A tracked ticket's close wins over it. |
| `note` | A short note, up to 300 characters |
| `order` | A whole number up to 1,000,000: its place in the stage. Default is its own number. |

Its parent is a live stage (rule `PJ-001`). Worked out on every read: `finished`, `dropped` and `tracks` (the items it tracks).

## How a step is counted

- A step is finished when every ticket or epic (`FT-n`) it tracks is closed. A step that tracks none, or only an article or an asset, is finished by its own `done` flag.
- A step is dropped when every ticket it tracks is closed and none of them as done (as won't do, duplicate or obsolete). A dropped step counts toward neither done nor total, so work that will never happen does not hold progress back. A stage whose steps are all dropped weighs like a stage with no steps.
- To `find`, a finished or dropped step is closed for `state`; any other step is open.
- An article or an asset that a step tracks is shown beside it and never counted.

Only a step tracks, and never itself (rule `PJ-003`).

## Example

```
{"op":"create","kind":"step","parent":"ST-2","fields":{"text":"Cut the frame","effort":3}}
```

Then tie it to a ticket, so closing the ticket finishes the step: `{"op":"track","step":"SP-3","item":"FT-87"}`.

## See also

- [stage](../item-kind/stage.md): the box the step is in
- [track](../plan-op/track.md): tie a step to a ticket
- [untrack](../plan-op/untrack.md): remove the tie
- [tracks](../guide/links.md): the link behind it
