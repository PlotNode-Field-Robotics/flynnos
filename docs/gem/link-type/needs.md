---
id: needs
kind: link-type
summary: link type `needs`
spec_hash: 4117e13dbdd6d6af
---

# needs

`needs` links a stage to an earlier stage it cannot start before: `ST-3 needs ST-1`. The stage then reads `waiting` (if it is `ready`) until the earlier one is `done`.

Add and remove it with the ops `depend` and `undepend`, or with the core `link` and `unlink` (`type: needs`). A loop is refused `cycle`, edges in the same batch included. Both ends must be stages of the same project (rule PJ-002).

Why: the order of the build is the shape of the chart, and the waiting status follows from it.
