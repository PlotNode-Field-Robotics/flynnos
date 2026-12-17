---
id: merge_tags
kind: plan-op
summary: Fold several tags into one on every ticket that has them
spec_hash: 39956a2d0c912e59
---

# merge_tags

Folds tags into one: each ticket that carries a `from` tag gets the `into` tag and loses the old ones. It stands for a `for_each` of `tag` ops with no versions.

## What it needs

- `from`: 1 to 20 tags. It may not hold `into`.
- `into`: the tag to keep: lower-case letters, digits and hyphens, at most 40, starting with a letter or digit.

## What comes back

A `for_each` with one `tag` op per ticket found, so the plan lists each ticket. Voided tickets are skipped.

## When it fails

- `not_found`: no ticket carries any `from` tag.
- `too_many`: more than 200 tickets carry them. Merge one tag at a time.
- `invalid_argument`: `from` is not a list of 1 to 20 strings, `into` is not a tag, `from` holds `into`, or an unknown property.

## Example

```json
{"op":"merge_tags","from":["solar-power","pv"],"into":"solar"}
```

## See also

- [tag](../plan-op/tag.md): add or move tags on one ticket
- [for_each](../plan-op/for_each.md): what this turns into
- [tags](../registry/tags.md): the tags in use
