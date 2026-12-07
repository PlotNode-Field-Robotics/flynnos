---
id: @codex
kind: registry
summary: `get` registry @codex
spec_hash: 74321df2a7393849
---

# @codex

The Codex landing: what is in the knowledge store, in one call.

`get {"ids":["@codex"]}` gives `{count, claims, files, pinned, favorites, recent (last 10 changed), most_used (top 10), index (areas with counts, parents rolled up), tags, needs {disputed claims, waiting_files}, search, write, update}`.

Example: the PORTAL CODEX screen is drawn from this one read: index on the left, favourites on the right, top 10 and last 10 in the middle, and "needs Flynn" for disputed claims and uploaded files that still have no article.

`most_used` counts changes, comments and links into an article (`touches`); opens are not written to the ledger. `write` is the one-call recipe for a whole article.

Why: an agent should learn what the Codex holds and how to write to it with one cheap read.
