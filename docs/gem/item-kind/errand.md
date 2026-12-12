---
id: errand
kind: item-kind
summary: item kind `errand`
spec_hash: ebb27283b1f4842e
---

# errand

An errand (`FT-n`) is a trip or a stop to make.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Statuses: todo, done, canceled. Example: `{"op":"create","kind":"errand","fields":{"subject":"Pick up the order"}}`.

Why: an errand is either done or not, so it has the shortest list.
