---
id: create
kind: plan-op
summary: plan/apply op `create`
spec_hash: c2b588371dedae7c
---

# create

Makes a new item. It can also make it closed in the same step, so an issue that is already fixed takes one plan, not two.

Examples:

- `{"op":"create","kind":"task","fields":{"subject":"order brackets"}}`
- Already fixed: `{"op":"create","kind":"bug","fields":{"subject":"gauge read zero","status":"fixed"}}` or `{"op":"create","kind":"task","resolution":"wont_do","fields":{"subject":"not doing this"}}`. A done or canceled status, or a `resolution`, closes the item as it is made; the kind's own rules pick the status and resolution, as `close` does. `resolution` may sit beside `fields` or inside them.
- With a name, so later ops in the same plan can reach it: `{"op":"create","kind":"task","as":"$t","fields":{"subject":"x"}}`, then `{"op":"tag","id":"$t","tags":["shed"]}` (see `update`, `close` and `tag`).

Why: a ticket that ends up closed should not need a second plan just to be closed.
