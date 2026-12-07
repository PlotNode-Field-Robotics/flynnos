---
id: @codex/related
kind: registry
summary: `get` registry @codex/related
spec_hash: 1bceb840f6ba9a05
---

# @codex/related

"Possibly related" for one article: other articles that share tags, shared words, or shared assets and links.

`get {"ids":["@codex/related/CDX-3"]}` gives `{id, count, related:[{id, title, score, why:{tags, words, links, linked}}]}`, best first, at most 8.

Why: the article pop-up shows these so a procedure is not read without the dispute or the manual next to it (F-041 #2).
