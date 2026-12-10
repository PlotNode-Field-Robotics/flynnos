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

Paging (FT-360): a feed read (`since` or no `id`) that is cut says `truncated` and `next_since`; send it as `since` in the next call. In a `brief` `changes` block `more` is a bool (as in the log feeds) and `next_since` is the same marker (FT-412). The old `{tool, arguments}` pointer is kept one release as `changes.more_call`.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.
