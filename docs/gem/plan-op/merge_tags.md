---
id: merge_tags
kind: plan-op
summary: plan/apply op `merge_tags` (tickets plugin)
spec_hash: 39956a2d0c912e59
---

# merge_tags

`merge_tags` folds several tags into one: every ticket that carries one of the `from` tags gets the `into` tag, and loses the old one. At most 20 tags go in one call and at most 200 tickets are retagged.

Example: `{"op":"merge_tags","from":["solar-power","pv"],"into":"solar"}`.

Why: tags drift (`solar-power`, `pv`, `solar`); one op tidies them without editing each ticket by hand.
