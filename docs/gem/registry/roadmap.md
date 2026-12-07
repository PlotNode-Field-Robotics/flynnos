---
id: @roadmap
kind: registry
summary: `get` registry @roadmap
spec_hash: 791837d77ad4f1de
---

# @roadmap

`get @roadmap` returns every project with its whole flow chart in one call: stages in flow order, each with type, stored and shown status, goal, exit requirements, effort, progress, steps done and total, what it needs and what needs it, and its steps with the tickets they track.

`get {"ids":["@roadmap"]}` gives `{count, projects:[{id, name, status, progress, steps_done, steps_total, stages:[{id, name, type, status, effective, goal, exit, blocked_note, effort, progress, steps_done, steps_total, version, needs, needed_by, steps:[{id, text, effort, finished, dropped, tracks:[{id, closed, title}]}]}]}], stage_types, stage_statuses, add, depend, track}`.

Why: the PORTAL roadmap and Claude both need the whole chart at once; a find per stage and per step would be slow and could disagree.
