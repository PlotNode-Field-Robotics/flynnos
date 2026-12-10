---
id: release
kind: mcp-tool
summary: Release claims (one or many, all or nothing)
spec_hash: 41cd89c373c50760
---

# release

Gives a lease back, one claim or many at once.

```
release {"claim": "cl-3", "token": "...", "idempotency_key": "k-9d8c7b6a"}
```

Why: Others can then change the items without waiting for the lease to expire.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

Over MCP each claim always needs its token. A batch is all or nothing under one key: one bad or duplicate claim refuses all of them and names each problem.

The result carries a write receipt in `data.receipt` (seq range, full record hash, tree size, checkpoint reference); see `apply`.
