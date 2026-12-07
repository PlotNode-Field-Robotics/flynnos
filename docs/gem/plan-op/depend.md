---
id: depend
kind: plan-op
summary: plan/apply op `depend` (projects plugin)
spec_hash: 8846ba552e764463
---

# depend

Makes a stage wait for an earlier stage.

`{"op":"depend","stage":"ST-3","on":"ST-1"}` (`$handles` work in both)

It becomes `link` of type `needs`. A stage cannot need itself, a stage of another project (PJ-002) or an earlier stage that already needs it (`cycle`).

Why (F-041 #3): "waiting on an earlier stage" is set from these links, never typed.
