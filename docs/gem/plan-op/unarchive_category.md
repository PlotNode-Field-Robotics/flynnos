---
id: unarchive_category
kind: plan-op
summary: plan/apply op `unarchive_category` (tickets plugin)
spec_hash: 0656e0f7632cb9d1
---

# unarchive_category

Shows a hidden (archived) category again, so tickets can be filed there.

`{"op":"unarchive_category","code":"home.garden"}`

`{"op":"unarchive_category","code":"home"}` shows the area alone. Its sub-categories stay hidden, because some may have been hidden on purpose before; show each one you want.

- **Sub-category:** anyone may show one, once its area is shown (CLU `TK-011`).
- **Area:** the owner only (`TK-014`). In the Portal that is a fresh passkey check for that one change (FT-685).
- A category that is not archived is refused (`illegal_state`), an unknown code too (`not_found`).
- If the owner set the field, an agent must give a `reason`.

Why: hiding should be easy to take back, without a raw update of the record.
