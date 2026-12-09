---
id: claim
kind: mcp-tool
summary: Claim items (a lease) or renew one
spec_hash: 5c42cfa3010e4083
---

# claim

Takes a lease on items so nobody else changes them until it expires.

```
claim {"ids": ["T-12"], "idempotency_key": "k-1a2b3c4d"}
```

Why: Two agents on the same item would overwrite each other; a lease says who is working on it.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
