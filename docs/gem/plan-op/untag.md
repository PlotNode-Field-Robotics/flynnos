---
id: untag
kind: plan-op
summary: Take tags off an item
spec_hash: 0cceb1d3722af697
---

# untag

Takes tags off an item. It needs no version.

## What it needs

- `id`: the item, or a `$handle` made earlier in the plan.
- `tags`: 1 to 20 tags to remove. `remove` is the same list, the name `history` shows; send one spelling, not both.

`apply` takes an untag by id with no plan.

## What comes back

A plan row with the tags really removed. A tag the item does not have is skipped.

## When it fails

- `invalid_argument`: no tags, more than 20, or a tag that is not a string.
- `not_found`: no such item.
- `locked`: someone else claimed the item.
- Taking off a tag a person set (like `read-me`, which Flynn adds) needs a `reason`: rule KR-001 refuses without one.

## Example

```
{"op":"untag","id":"FT-5","tags":["shed"]}
```

With a reason, as `read-me` needs:

```
{"op":"untag","id":"FT-5","remove":["read-me"],"reason":"read the photo"}
```

## See also

- [tag](../plan-op/tag.md): put tags on
