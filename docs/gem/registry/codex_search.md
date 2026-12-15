---
id: @codex/search
kind: registry
summary: Search the articles by words and filters
spec_hash: c6033681bcfd4f74
---

# @codex/search

Searches the Codex articles. Put your words after the slash.

## What comes back

`get {"ids":["@codex/search/eg4 firmware"]}` gives `query`, `count` (all matches) and `hits`, the best 30. A hit has `id`, `title`, `v`, `score` and, when they exist, `area`, `type`, `tags`, `pinned`, `marks` (the marks of its claims) and a `snippet`. `partial` appears when no article has every word and these have some of them.

How it matches:

- Every word must match. The last word also matches as a start from three letters (`inver` finds inverter). Singular and plural match.
- Words in the title and tags count most, then file names, body, notes and claims, then text taken from files.
- Filters: `tag:solar`, `area:solar.eg4`, `type:how-to`, `claim:tested`, `has:file` (or `has:files`), `asset:AS-12`, `pinned:yes` or `pinned:no` (`true` and `false` work too). `-word` leaves out articles with that word. `CDX-12` finds that article.
- A filter value it does not understand (`pinned:maybe`, `has:pdf`, an unknown claim mark) is left out and named under `ignored`; a `key:value` of no known key (`tga:solar`) is searched as words and named under `searched_as_words`. Either one adds `filters`, the list of filters it takes.
- At most 12 words are used, in the first 300 characters.

It is a word search built in memory. Search by meaning is not built. With nothing after the slash you get a usage line.

## Example

```
get {"ids": ["@codex/search/eg4 firmware tag:solar -old"]}
```

## See also

- [related](../registry/codex_related.md): articles near one article
- [tags](../registry/codex_tags.md): the tags to filter by
- [codex](../registry/codex.md): the Codex landing
