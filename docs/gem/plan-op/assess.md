---
id: assess
kind: plan-op
summary: plan/apply op `assess` (assets plugin)
spec_hash: 995bbc568c296d33
---

# assess

Records how sure the assessor is that an asset (usually an import) is real and right: a confidence from 0 to 1 and a reason.

`{"op":"assess","id":"AS-12","confidence":0.95,"reason":"model and serial match the receipt"}`

The reason is required. It is stored in the asset's `review` with who assessed it and when, and recorded with the change. Assess and confirm can go in the same plan: `[{"op":"assess",...},{"op":"confirm","id":"AS-12"}]`.

Why (F-008): imports arrive unconfirmed. Claude does a first pass, gives each a confidence with a reason, confirms those it can (0.9 or more, CLU `AS-002`), and leaves the rest for the owner.
