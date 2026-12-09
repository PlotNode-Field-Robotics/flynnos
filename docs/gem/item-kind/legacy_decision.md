---
id: legacy_decision
kind: item-kind
summary: item kind `legacy_decision`
spec_hash: 4acc0b14dc4f4e02
---

# legacy_decision

A legacy decision (`D-n`) is a decision from the older numbered series, kept exactly as it was written. It is history: it is stored word for word, not reshaped, and after it is written it is not changed.

Fields: `title`*, `decided_at`, `when_text`, `who`, `heading` (the heading line as written), `md` (the section as written), `group_of` (a member of a grouped heading points at the first; `D-6` and `D-006` are the same id and are stored as `D-6`), `addenda` (each: `title`, `body`, `at`, and optionally `pos` and `heading`, the verbatim heading line), `file_pos`, `import_key`, `import_hash`. It shows padded: `D-084`; `D-84` finds the same one.

Example: `{"op":"create","kind":"legacy_decision","fields":{"title":"Old choice","heading":"D-001: Old choice"}}`

Why: the old series is a record of what happened, and a record is only worth keeping if nobody tidies it.
