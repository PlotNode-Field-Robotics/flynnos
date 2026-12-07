---
id: @gem/page
kind: registry
summary: `get` registry @gem/page
spec_hash: b1e3c3b64ab2730b
---

# @gem/page

`get @gem/<kind>/<slug>` reads one GEM page: its id, summary, `spec_hash`, `stub` flag and `body` (the Markdown under the page's front matter). Ask for up to 50 per call; if the answer is bigger than `max_bytes` the rest come back in `omitted_ids` to ask for again. An unknown page is listed under `not_found`.

```
get {"ids": ["@gem/mcp-tool/get", "@gem/registry/devices"]}
get {"ids": ["@gem/mcp-tool/get"], "fields": ["summary"]}
```

Find `<kind>` and `<slug>` in `get @gem`. A page body past 64 KB is cut and marked `truncated`.

Why: a page is one read, so a person or Claude can open exactly the help they need.
