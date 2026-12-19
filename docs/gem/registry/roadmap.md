---
id: @roadmap
kind: registry
summary: Every project's whole flow chart: stages, steps and what each needs
spec_hash: 791837d77ad4f1de
---

# @roadmap

Every project with its whole flow chart in one read: its stages in flow order, what each stage needs and what needs it, and its steps with the tickets they track. Read it instead of one `find` per stage.

## What comes back

`get {"ids":["@roadmap"]}` gives `count`, `projects`, `stage_types`, `stage_statuses`, `shown_statuses` (how the shown status differs from the stored one) and the ready-made ops `add`, `depend` and `track`.

`get {"ids":["@roadmap/PJ-3"]}` reads one project. `@roadmap/stages` and `@roadmap/PJ-3/stages` give the stages without their steps (each stage keeps `steps_done` and `steps_total`), which is much shorter. Keys that hold nothing are left out: a `null`, a `false` (`dropped`) or an empty list (`tracks`, `needs`) is not sent, so a missing key means its empty value. A project has `id`, `name`, `status`, `body`, `version`, `progress`, `steps_done`, `steps_total` and `stages`. A stage has `id`, `name`, `type`, `status` (stored) and `effective` (shown), `goal`, `exit`, `blocked_note`, `effort`, `progress`, `steps_done`, `steps_total`, `version`, `needs`, `needed_by` and `steps`. A step has `id`, `text`, `effort`, `finished`, `dropped` and `tracks`, each with the tracked item's `id`, `closed` and `title`. A step is finished when every ticket it tracks is closed, or, if it tracks none, when its `done` flag is set. `effective` is `waiting` for a stage that is `ready` but needs a stage that is not done.

## Example

```
get {"ids": ["@roadmap"]}
```

## See also

- [depend](../plan-op/depend.md): make a stage need an earlier one
- [track](../plan-op/track.md): tie a step to a ticket
- [get](../mcp-tool/get.md): how a lookup list is read
