---
id: untag
kind: plan-op
summary: plan/apply op `untag`
spec_hash: 0cceb1d3722af697
---

# untag

Takes tags off an item. It needs no version.

Examples:

- `{"op":"untag","id":"FT-5","tags":["shed"]}`
- The same with the name `history` shows: `{"op":"untag","id":"FT-5","remove":["shed"]}`. `remove` is the same list as `tags` here; send one of them, not both.
- An item made earlier in the same plan: `{"op":"untag","id":"$t","tags":["draft"]}`.

Why: one spelling that matches what `history` shows.
