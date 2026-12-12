---
id: bug
kind: item-kind
summary: item kind `bug`
spec_hash: af8f2f8a5b62a64f
---

# bug

A bug (`FT-n`) is something that does not work as it should.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `severity` (low, normal, high, critical), `repro` and `repo`. Statuses: new, confirmed, fixing, review, waiting, fixed, wont_fix. Example: `{"op":"create","kind":"bug","fields":{"subject":"Gauge reads zero","severity":"high"}}`.

Why: a bug needs steps to reproduce it and a way to say how bad it is.
