---
id: maintenance
kind: item-kind
summary: item kind `maintenance`
spec_hash: 43d65fc99ed5b0a5
---

# maintenance

A maintenance ticket is work done to keep a thing working: an oil change, a filter swap, a firmware update on a charge controller.

It is always `about` an asset (CLU `TK-003`, enforced): the link goes in the same op that makes it.

- `{"op":"create","kind":"maintenance","fields":{"subject":"oil change"},"links":[{"type":"about","to":"AS-7"}]}`
- A task becoming maintenance: `[{"op":"update","id":"FT-12","expected_version":"v:2","set":{"kind":"maintenance"}},{"op":"link","from":"FT-12","type":"about","to":"AS-7"}]`
- No asset yet? Find it (`find {"kinds":["asset"],"text":"truck"}`), create it, or use a `task` or `chore` instead.

Statuses: todo, scheduled, doing, waiting_parts, done, skipped. Extra fields: `parts` and `cost`.

Why: "everything done to the truck" is the asset's `log`, and meter-based series (every 5,000 miles) need the asset; a maintenance ticket with no asset falls out of both.
