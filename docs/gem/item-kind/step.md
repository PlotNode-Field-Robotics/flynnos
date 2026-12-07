---
id: step
kind: item-kind
summary: item kind `step`
spec_hash: 7872330b7d1d1109
---

# step

A step (`SP-n`) is one piece of work inside a stage. Its parent is the stage.

Fields: `text`, `effort` (weight in the stage's progress; default 1), `done` (a hand-set flag for a step that tracks no ticket), `note` and `order`. Computed: `finished`, `dropped` and `tracks`.

A step is **finished** when every ticket or epic it tracks is closed. A step that tracks no ticket is finished by its own `done` flag. A step is **dropped** when every ticket it tracks is closed and none of them as done (won't do, duplicate, obsolete): a dropped step counts toward neither done nor total, so progress is not held back by work that will never happen (F-044). A stage whose steps are all dropped weighs like a stage with no steps. An article or an asset it tracks is shown beside it and never counted.

Examples:
- `{"op":"create","kind":"step","parent":"ST-2","fields":{"text":"Cut the frame","effort":3}}`
- `{"op":"track","step":"SP-3","item":"FT-87"}` makes closing FT-87 finish the step.

Why (F-041): progress comes from the real tickets, so the roadmap cannot drift from the work.
