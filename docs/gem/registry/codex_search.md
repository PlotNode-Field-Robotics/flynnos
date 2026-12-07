---
id: @codex/search
kind: registry
summary: `get` registry @codex/search
spec_hash: c6033681bcfd4f74
---

# @codex/search

Search the articles. Put your words after the slash.

`get {"ids":["@codex/search/eg4 firmware"]}` gives `{query, count, hits:[{id, title, score, area, type, tags, marks, snippet, v}], partial?}`.

- All words must match; the last word also matches as a start (`inver` finds inverter); plural and singular match. If no article has every word you get the ones with some, and `partial` says so.
- Filters: `tag:solar area:solar.eg4 type:how-to claim:tested has:file asset:AS-12 pinned:yes`; `-word` leaves out articles with that word; `CDX-12` finds that article.
- Where words are found counts: title and tags most, then file names, body, notes and claims, then text pulled out of files (the article's `extracted`).

Why: this is the text search of F-041 (FTS5 first; the store has no SQL, so it is the same idea built in memory). Meaning-based search is not built.
