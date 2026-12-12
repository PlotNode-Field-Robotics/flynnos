---
id: archive_category
kind: plan-op
summary: plan/apply op `archive_category` (tickets plugin)
spec_hash: 5992946eccec0cc5
---

# archive_category

Hides a category: no ticket can be filed there any more, and pickers stop offering it. Nothing is deleted, and tickets already in it keep it and its name.

`{"op":"archive_category","code":"home.garden"}`

`{"op":"archive_category","code":"home"}` hides the area and its live sub-categories in the same step.

- **Sub-category:** anyone may hide one.
- **Area:** the owner only (CLU `TK-014`). In the Portal that is a fresh passkey check for that one change (FT-685).
- `unarchive_category` shows it again.

Why: a shelf nobody uses should leave the list without losing the history on it.
