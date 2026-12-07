---
id: @codex/versions
kind: registry
summary: `get` registry @codex/versions
spec_hash: 01c7bc63b8dd116f
---

# @codex/versions

Every version of an article: who changed it, when, which fields, and the reason given.

`get {"ids":["@codex/versions/CDX-3"]}` gives `{id, current, versions:[{v, at, by, what, fields, reason?}]}`, oldest first.

Why: every text version is kept (F-041 #1). Roll one back with `rollback_article`; the diff is `@codex/diff`.
