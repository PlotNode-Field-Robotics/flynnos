---
id: question
kind: item-kind
summary: item kind `question`
spec_hash: 8ec5efaab7c1d610
---

# question

A question (`FT-n`) is something that needs an answer, usually from the owner. Only the owner writes the `answer`.

All ticket kinds share the fields `subject`* (one line), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `choices`, `recommendation` and `answer`. Statuses: open, asked, answered, dropped. Example: `{"op":"create","kind":"question","fields":{"subject":"Which charger?","choices":["a","b"]}}`.

Why: an answer is a decision, and only its owner makes decisions. Decisions themselves are their own records (`F-n`), no longer a ticket kind.
