---
id: @codex/tags
kind: registry
summary: `get` registry @codex/tags
spec_hash: 28631db6dc62f5b8
---

# @codex/tags

The tag list: the starter list (kept as data in the code) first, then every other tag in use, each with how many articles carry it.

`get {"ids":["@codex/tags"]}` gives `{count, tags:[{tag, about?, n, starter?}], rule, propose}`.

Use a listed tag. A new one needs a `reason` on the op that adds it (rule CDX-001) and warns `similar_tag` when it looks like a listed one. The `tag` op warns but is not refused (a known gap: the rules engine does not yet hand a tag op's tags to a rule).

Why: Claude proposes tags with a reason instead of inventing near-duplicates; "solar-panel" and "solar-panels" should not both exist.
