---
id: @codex/related
kind: registry
summary: Articles that may belong next to one article
spec_hash: 1bceb840f6ba9a05
---

# @codex/related

Lists other articles that may be related to one article: they share tags, key words, assets or links. A procedure should not be read without the dispute or the manual next to it.

## What comes back

Put the article after the name: `@codex/related/CDX-3`. The answer is `id`, `count` and `related`, best first, at most 8. Each row has `id`, `title`, `v`, `score` and `why`. `why` may hold `tags` (shared), `words` (at least three shared key words, up to six shown), `links` (shared assets and links) and `linked` (true when the two link to each other). Rows with a score under 2 are left out.

An id that is not an article answers with `error` (what is wrong), `usage` and `known` (every Codex read) instead of an item. With nothing after the slash you get a usage line.

## Example

```
get {"ids": ["@codex/related/CDX-3"]}
```

## See also

- [search](../registry/codex_search.md): search by words
- [codex](../registry/codex.md): the Codex landing
- [get](../mcp-tool/get.md): read an article
