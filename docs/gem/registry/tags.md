---
id: @tags
kind: registry
summary: Every ticket tag in use, with its count
spec_hash: 387617f0020c0f7e
---

# @tags

The list of tags used on tickets, most used first. Read it before you add a tag, so you reuse one instead of inventing a near copy.

## What comes back

`get {"ids":["@tags"]}` gives `count`, `tags` and `merge`. `tags` is a list of pairs `[tag, n]`: the tag and how many tickets carry it, most used first, ties by name. `merge` is a ready op that folds old tags into one.

## Example

```
get {"ids": ["@tags"]}
```

## See also

- [merge_tags](../plan-op/merge_tags.md): fold several tags into one
- [tag](../plan-op/tag.md): add tags to an item
- [categories](../registry/categories.md): the other list a ticket uses
- [tags of the Codex](../registry/codex_tags.md): the article tag list
