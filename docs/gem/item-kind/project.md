---
id: project
kind: item-kind
summary: item kind `project`
spec_hash: 94581d419b1eaad5
---

# project

A project (`PJ-n`) is a thing being built, with a roadmap: FlynnOS, a rover, a solar shed. Its stages (`ST-n`) are its children.

Fields: `name` (shown large at the top of the roadmap), `status` (active, paused, done, dropped; default active) and `body`. Read the whole roadmap with `get @roadmap`. Computed on a project: `stages` (`{total, done}`), `steps_done`, `steps_total` and `progress` (0 to 1, by effort).

Examples:
- `{"op":"create","kind":"project","as":"$p","fields":{"name":"FlynnOS"}}`
- `{"op":"create","kind":"stage","parent":"$p","fields":{"name":"Ticket system"}}` adds a stage in the same plan.

Why: tickets already link to a project (`in_project`); the project is also where the flow chart of stages lives.
