---
id: add_category
kind: plan-op
summary: plan/apply op `add_category` (tickets plugin)
spec_hash: 63b5381073a81ab2
---

# add_category

Adds a ticket category: a shelf tickets are filed on. A code is an area (`home`) or an area and a sub-category (`home.garden`); the label is the name people read.

`{"op":"add_category","code":"home.garden","label":"Garden"}`

`{"op":"add_category","code":"garden","parent":"home","label":"Garden"}` is the same thing.

- **Sub-category:** anyone may add one, under an area that is not archived (CLU `TK-011`).
- **Area (top level):** the owner only (`TK-010`): `sudo flynnosd owner add-category`, or in the Portal a fresh passkey check for that one change (FT-685). The check is bound to the code and the label, so it approves exactly the area that was shown. The step-up takes `code`, `label` and `reason` and nothing else, and never a code with a dot. A signed-in session without the check, and an agent, are refused.
- A code is used once, archived ones included (`TK-012`), and never changes (`TK-013`). To rename, update the label: `{"op":"update","id":"CAT-3","expected_version":"v:1","set":{"label":"Yard"}}`.

Why: agents and people need new shelves as work grows, but the top level stays Flynn's so it stays short (F-012).
