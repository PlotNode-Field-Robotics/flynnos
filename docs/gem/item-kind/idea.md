---
id: idea
kind: item-kind
summary: item kind `idea`
spec_hash: 24bd9d4daa7c5add
---

# idea

An idea (`FT-n`) is a thought saved so it is not lost. It has no children, and it is the kind a quick `capture` creates.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Close an idea with resolution `done` (it becomes `promoted`) or `dropped`. Statuses: new, exploring, parked, promoted, dropped. Example: `{"op":"capture","subject":"Shed light on a timer"}`.

Why: capturing must cost one line, so ideas get their own kind that can later be promoted to a real task.
