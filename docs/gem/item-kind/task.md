---
id: task
kind: item-kind
summary: item kind `task`
spec_hash: 023f045635e4351f
---

# task

A task (`FT-n`) is one piece of work to do.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Statuses: backlog, todo, doing, waiting, done, canceled. Example: `{"op":"create","kind":"task","fields":{"subject":"Fix the gate latch"}}`.

Why: the everyday kind, with the shared statuses most work needs.
