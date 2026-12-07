---
id: locate
kind: plan-op
summary: plan/apply op `locate` (assets plugin)
spec_hash: 4f9d89478b9be3d2
---

# locate

Says where an asset is, by hand: a manual location reading.

`{"op":"locate","asset":"AS-7","place":"PL-2"}` (optional `at`, `note`)

It writes a reading with meter `@location`, source manual and confidence 1. It is merge-safe, so it may go to `apply` without a plan.

The location rule (§5.2): the latest manual reading holds, until a newer non-manual reading names another place with confidence 0.8 or more, or three non-manual readings in a row name that place within 30 minutes. The asset's computed `location` says `{place, since, source, confirmed, reading}`; `confirmed` is true only for a manual one.

Why (F-010): radio and device readings are hints; a person saying where something is wins until the hints are strong.
