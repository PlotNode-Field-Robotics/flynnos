---
id: epic
kind: item-kind
summary: item kind `epic`
spec_hash: fcf4440bf771367b
---

# epic

An epic (`FT-n`) is a big goal made of other tickets, which sit under it.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `goal` and `acceptance` (a checklist). Statuses: backlog, todo, active, done, canceled. Example: `{"op":"create","kind":"epic","fields":{"subject":"Solar shed","goal":"Power from the sun"}}`.

Why: a goal too big for one ticket needs a place to hold its parts together.
