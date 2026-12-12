---
id: question
kind: item-kind
summary: item kind `question`
spec_hash: 2050102f9b25203d
---

# question

A question (`FT-n`) is something that needs an answer, usually from the owner. Only the owner writes the `answer`.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `choices`, `recommendation`, `answer`, and `import_key` and `import_hash` (set by the importer so a re-run finds the question again; older questions kept the same two values in `origin_note`, still read). Statuses: open, asked, answered, dropped. Example: `{"op":"create","kind":"question","fields":{"subject":"Which charger?","choices":["a","b"]}}`.

Why: an answer is a decision, and only its owner makes decisions. Decisions themselves are their own records (`F-n`), no longer a ticket kind.
