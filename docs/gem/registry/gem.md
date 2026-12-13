---
id: @gem
kind: registry
summary: `get` registry @gem
spec_hash: 6afce6e1b0225b16
---

# @gem

`get @gem` lists every GEM page and section the connected FlynnOS knows: its kind, slug, id, one-line summary, and whether it is still a generated placeholder (`stub`). A section is a small thing, like one status, that is written inside a bigger page; its row says which one in `part_of` (`item-kind/bug`). The counts are per kind, and `sections` says how many of the rows are sections. The pages are the files of `docs/gem`, built into the `flynnos-mcp` binary, so what ARCADE serves is always what was written for that exact code.

```
get {"ids": ["@gem"], "max_bytes": 200000}
```

A call that asks for fewer bytes may come back with `truncated`; raise `max_bytes` (the list is large). Read-only, no scope beyond `flynnos:read`, nothing is looked up in the ledger.

Why: Claude and the Portal's Help screen read the same pages through the one tool they already have, with no second protocol. To read a page see `@gem/page`.
