---
id: find
kind: mcp-tool
summary: Find items: filters plus text, compact rows
spec_hash: efd210a029baf131
---

# find

Searches and lists items by kind, status, tag or text, as short rows.

```
find {"queries": [{"text": "login"}]}
```

Why: One call can ask up to ten questions and share one byte budget.

Filter by when an item last changed with `updated`: `find {"queries": [{"filter": {"updated": {"gte": "2026-12-01"}}}]}`. It takes `gt`, `gte`, `lt`, `lte`, `eq`, `ne` with either milliseconds since 1970 (UTC) or a date in the home zone (America/Phoenix by default), such as `2026-12-01` or `2026-12-01T09:30`. A bare date means the whole day: `gte` and `lt` use its first moment, `lte` and `gt` its last, so `{"lte": "2026-12-01"}` includes that day. Sort with `"order": "-updated"`.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
