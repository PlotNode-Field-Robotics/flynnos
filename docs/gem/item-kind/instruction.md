---
id: instruction
kind: item-kind
summary: item kind `instruction`
spec_hash: b9333cb5db15ab7f
---

# instruction

An instruction (`IN-n`) is one section of an instruction file (RULES.md, STANDING-ORDERS.md, AGENTS.md or CLAUDE.md), kept word for word, so a change to the instructions is never silent. It is a Class 2 record: proposed until the owner confirms it. Instructions are never served in `brief`; rules are.

Fields: `file`* (one of the four files), `code`* (R5, SO-1, head), `md`* (the section, heading included), `file_pos`, `state`, `goes_live`, `confirmed_hash`, `confirm_note`, `label`, `retired_by`, `import_key`, `import_hash`.

Example: `{"op":"create","kind":"instruction","fields":{"file":"RULES.md","code":"R1","md":"## R1\ntext"}}`

Why: the files that steer agents become records with a history, and the copy of the file can be written back exactly.
