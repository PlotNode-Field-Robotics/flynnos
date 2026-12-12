---
id: maintenance
kind: item-kind
summary: item kind `maintenance`
spec_hash: 66967dbb9f52cbbd
---

# maintenance

Maintenance (`FT-n`) is upkeep of something that is owned: service, replace, inspect.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `parts` (a list) and `cost`. Statuses: todo, scheduled, doing, waiting_parts, done, skipped. Example: `{"op":"create","kind":"maintenance","fields":{"subject":"Change the oil","parts":["filter"]}}`.

Why: upkeep waits for parts and dates, so it has statuses for that.
