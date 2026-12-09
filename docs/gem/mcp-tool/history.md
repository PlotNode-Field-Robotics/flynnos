---
id: history
kind: mcp-tool
summary: Change history of one item, or the change feed
spec_hash: a4487d40232737fa
---

# history

Shows who changed what and when, for one item, many items, or the whole feed.

```
history {"id": "T-12"}
history {"since": "m:120", "limit": 50}
```

Why: It is the audit trail, and a feed you can follow from a marker.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
