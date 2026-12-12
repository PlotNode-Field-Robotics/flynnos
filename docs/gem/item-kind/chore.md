---
id: chore
kind: item-kind
summary: item kind `chore`
spec_hash: 408b791753612d33
---

# chore

A chore (`FT-n`) is a small job that comes round again: feed, clean, check.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Statuses: todo, doing, done, skipped. Example: `{"op":"create","kind":"chore","fields":{"subject":"Clean the filters"}}`.

Why: a chore is never waiting or blocked, so it keeps a short list of statuses.
