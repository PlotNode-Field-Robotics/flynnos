---
id: purchase
kind: item-kind
summary: item kind `purchase`
spec_hash: 49fe8991de157514
---

# purchase

A purchase (`FT-n`) is something to buy, from wanted to received.

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due` and `waiting_on` (required while waiting). `get @kinds` lists each kind's statuses and extra fields.

Extra fields: `vendor`, `cost`, `url` and `qty`. Statuses: wanted, researching, ordered, received, canceled. Example: `{"op":"create","kind":"purchase","fields":{"subject":"Spare fuses","qty":4}}`.

Why: buying has its own path, from the wish to the box on the doorstep.
