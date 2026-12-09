---
id: release
kind: mcp-tool
summary: Release claims (one or many, all or nothing)
spec_hash: 8c4d7359f97c7fc7
---

# release

Gives a lease back, one claim or many at once.

```
release {"claim": "cl-3", "token": "...", "idempotency_key": "k-9d8c7b6a"}
```

Why: Others can then change the items without waiting for the lease to expire.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
