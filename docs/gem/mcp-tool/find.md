---
id: find
kind: mcp-tool
summary: Find items: filters plus text, compact rows
spec_hash: 6132dc5bd58273e7
---

# find

Searches and lists items by kind, status, tag or text, as short rows.

```
find {"queries": [{"text": "login"}]}
```

Why: One call can ask up to ten questions and share one byte budget.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; `structured_content` is unchanged.
