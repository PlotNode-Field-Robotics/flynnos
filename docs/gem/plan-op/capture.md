---
id: capture
kind: plan-op
summary: plan/apply op `capture`
spec_hash: f8b21de02fee6217
---

# capture

Quick capture of an idea (or, with `kind`, a bug, task or chore): only a subject is needed. It cannot clash with anything, so `apply` takes it with no plan.

Examples:

- `{"op":"capture","subject":"a light over the shed door"}`
- With more: `{"op":"capture","subject":"a light over the shed door","body":"needs a longer cable","tags":["shed"],"parent":"FT-12"}`. `body` and `tags` are optional; `parent` is optional too and must be an item that exists (not a `$handle`) that can have this child, and is not closed.

`kind` is optional: idea (the default), bug, task or chore. Same rules for every kind: only a subject, plus `body`, `tags`, `category`, `priority` and `parent`, so it stays merge-safe and `apply` takes it with no plan. Example: `{"op":"capture","subject":"crash on save","kind":"bug"}`. Any other kind is refused and the fix lists the four.

`category` and `priority` are optional too, so they can be filled at creation without a second call. They are checked as `create` checks them: category is a code (area or area.sub) that is live in `get @categories` (or `unsorted`), priority one of the kind's priorities. Example: `{"op":"capture","subject":"crash on save","kind":"bug","category":"home.solar","priority":"high"}`.

Anything else (a status, links) is a `create`, which needs a plan.

Why: capturing should be one cheap call, and a capture often belongs to a body of notes, a tag or a parent.
