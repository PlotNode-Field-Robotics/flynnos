---
id: @gem/page
kind: registry
summary: `get` registry @gem/page
spec_hash: 7c98252d07d5eb7e
---

# @gem/page

`get @gem/<kind>/<slug>` reads one GEM page: its id, summary, `spec_hash`, `stub` flag and `body` (the Markdown under the page's front matter). Ask for up to 50 per call; if the answer is bigger than `max_bytes` the rest come back in `omitted_ids` to ask for again. An unknown page is listed under `not_found`.

A page comes with all its sections, and lists them in `sections`. Ask for a section by its own name to get only that part: `@gem/status/bug.fixing` gives a few lines, not the whole `bug` page. Its `part_of` names the page it sits in.

```
get {"ids": ["@gem/mcp-tool/get", "@gem/registry/devices"]}
get {"ids": ["@gem/status/bug.fixing"]}
get {"ids": ["@gem/mcp-tool/get"], "fields": ["summary"]}
```

Find `<kind>` and `<slug>` in `get @gem`. A page body past 64 KB is cut and marked `truncated`.

Why: a page is one read, so a person or Claude can open exactly the help they need.
