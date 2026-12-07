---
id: track
kind: plan-op
summary: plan/apply op `track` (projects plugin)
spec_hash: 35447fc2b67232ed
---

# track

Says which ticket, epic, article or asset does a step's work.

`{"op":"track","step":"SP-3","item":"FT-87"}` (optional `note`; `$handles` work)

It becomes `link` of type `tracks`. When every tracked ticket or epic is closed the step is finished. Any item with an id may be tracked, so a Codex article (`CDX-n`) works as soon as Codex exists.

Why: the roadmap's progress follows Sea, so closing a ticket moves the chart.
