---
id: @codex/tags
kind: registry
summary: The article tag list, starter tags first, with counts
spec_hash: 28631db6dc62f5b8
---

# @codex/tags

The tags for Codex articles: the starter list first, then every other tag in use. Use a listed tag instead of making a near copy.

## What comes back

`get {"ids":["@codex/tags"]}` gives `count`, `tags`, `rule` and `propose`. Each tag row has `tag` and `n`, how many articles carry it. A starter tag also has `about` and `starter: true`. Other tags follow, most used first.

A tag that is on no list and on no article needs a `reason` on the op that sets it. A `create` or `update` without one is refused as `not_permitted` (rule CDX-001; the owner is exempt). The `tag` op only warns `new_tag` and asks for a reason. A tag that looks like a listed one warns `similar_tag`. `propose` is a ready-made `tag` op with a reason.

## Example

```
get {"ids": ["@codex/tags"]}
```

## See also

- [tag](../plan-op/tag.md): add tags to an article
- [tags](../registry/tags.md): the ticket tag list
- [search](../registry/codex_search.md): filter by `tag:`
