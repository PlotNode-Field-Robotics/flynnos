---
id: brief
kind: mcp-tool
summary: Orient: what changed, who holds what, what is blocked
spec_hash: 648f13cdc123d843
---

# brief

Orients you: what changed, who holds what, what is in progress and blocked, and what to do next.

```
brief {}
brief {"since": "m:120", "limit": 5}
```

Why: Start here so you are not working from a stale picture of the ledger.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
