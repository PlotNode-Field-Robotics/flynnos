---
id: capture
kind: plan-op
summary: plan/apply op `capture`
spec_hash: f8b21de02fee6217
---

# capture

Quick capture of an idea: only a subject is needed. It cannot clash with anything, so `apply` takes it with no plan.

Examples:

- `{"op":"capture","subject":"a light over the shed door"}`
- With more: `{"op":"capture","subject":"a light over the shed door","body":"needs a longer cable","tags":["shed"],"parent":"FT-12"}`. `body` and `tags` are optional; `parent` is optional too and must be an item that exists (not a `$handle`) that can have this child, and is not closed.

Anything else (a status, a priority, links) is a `create`, which needs a plan.

Why: capturing should be one cheap call, and a capture often belongs to a body of notes, a tag or a parent.
