---
id: @codex
kind: registry
summary: The Codex landing: what the knowledge store holds, in one read
spec_hash: 74321df2a7393849
---

# @codex

The landing page of the Codex, the store of articles: how much it holds, what is pinned or recent, and what needs the owner. One cheap read shows an agent what is there and how to write to it.

## What comes back

`get {"ids":["@codex"]}` gives:

- `count` (articles), `claims` and `files`.
- `pinned` and `favorites`: article rows.
- `recent`: the last 10 changed. `most_used`: the top 10 by `touches`, the count of changes, comments and links into an article. Opens are not recorded.
- `index`: the areas with counts, sub-areas rolled into their parent. `tags`: the 20 most used, as `[tag, n]`.
- `needs`: `disputed` (claims marked disputed, up to 20), `waiting_files` (stored files never attached, and named by no current field and no comment of any item, removed ones included; one taken off an attachment or left on a removed item is not waiting and is not offered, nor is one a hidden record ever used; one that only an older version of a text names does wait) and `waiting_count`.
- `search`, `write` and `update`: ready-made calls for searching, writing a whole article in one `apply`, and changing or rolling one back.

## Example

```
get {"ids": ["@codex"]}
```

## See also

- [search](../registry/codex_search.md): find articles
- [tags](../registry/codex_tags.md): the tag list
- [rollback_article](../plan-op/rollback_article.md): go back to an earlier version
- [get](../mcp-tool/get.md): how a lookup list is read
