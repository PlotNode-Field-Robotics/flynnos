---
id: build
kind: item-kind
summary: item kind `build`
spec_hash: 79f504d271344267
---

# build

A build (`FT-n`) is work with a clear finish line and pull requests: a feature, a package of code.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `repo`, `acceptance` (a checklist of done-when items) and `prs`. Statuses: backlog, todo, doing, review, waiting, done, canceled. Example: `{"op":"create","kind":"build","fields":{"subject":"Add the importer","repo":"flynnos"}}`.

Why: a build is judged by its acceptance checks, so it carries them.
