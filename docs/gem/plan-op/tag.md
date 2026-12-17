---
id: tag
kind: plan-op
summary: Put tags on an item, and take some off in the same step
spec_hash: 35656b5e03a2db20
---

# tag

Adds tags to an item, and can take some off in the same step. It needs no version, so it never clashes with other writers.

## What it needs

- `id`: the item, or a `$handle` made earlier in the plan.
- `tags`: 1 to 20 tags to add. `add` is the same list, the name `history` shows; send one spelling, not both.
- `untag`: up to 20 tags to take off. `remove` is the same list; send one spelling. A tag op may only remove.

`apply` takes a tag by id with no plan. The item may be closed.

## What comes back

A plan row with the tags really added and removed. Tags already there are not repeated. A `similar_tag` warning names an existing tag when a new one looks like it, so you can use that one instead.

## When it fails

- `invalid_argument`: no tags, more than 20, or a tag that is not a string.
- `not_found`: no such item.
- `not_permitted`: the tag is one only a person may add. `read-me` is the marker Flynn sets on a photo in the Portal; an agent that adds it is refused.
- `locked`: someone else claimed the item.
- Taking off a tag a person set needs a `reason` (rule KR-001).

## Example

```
{"op":"tag","id":"FT-5","tags":["shed","solar"]}
```

Add and remove together:

```
{"op":"tag","id":"FT-5","add":["done-wiring"],"remove":["shed"]}
```

## See also

- [untag](../plan-op/untag.md): only take tags off
- [update](../plan-op/update.md): `reason` and many items at once
