---
id: @gem
kind: registry
summary: `get` registry @gem
spec_hash: 0adb1c38449decd6
---

# @gem

`get @gem` lists every GEM page the connected FlynnOS knows: its kind, slug, id, one-line summary, and whether it is still a generated placeholder (`stub`). It also gives the counts per kind. The pages are the files of `docs/gem`, built into the `flynnos-mcp` binary, so what ARCADE serves is always what was written for that exact code.

```
get {"ids": ["@gem"], "max_bytes": 200000}
```

A call that asks for fewer bytes may come back with `truncated`; raise `max_bytes` (the list is large). Read-only, no scope beyond `flynnos:read`, nothing is looked up in the ledger.

Why: Claude and the Portal's Help screen read the same pages through the one tool they already have, with no second protocol. To read a page see `@gem/page`.
