---
id: tag
kind: plan-op
summary: plan/apply op `tag`
spec_hash: 35656b5e03a2db20
---

# tag

Adds tags to an item, and can take some off in the same step. It needs no version, so it never clashes with other writers.

Examples:

- `{"op":"tag","id":"FT-5","tags":["shed","solar"]}`
- Add and remove together, with the names `history` shows: `{"op":"tag","id":"FT-5","add":["done-wiring"],"remove":["shed"]}`. `add` is the same list as `tags`, and `remove` is the same list as `untag`; send one spelling of each, not both. A tag op may only remove (`{"op":"tag","id":"FT-5","remove":["shed"]}`).
- An item made earlier in the same plan: `{"op":"tag","id":"$t","tags":["shed"]}`.

Why: the words in the history of an item should work when you send them back.
