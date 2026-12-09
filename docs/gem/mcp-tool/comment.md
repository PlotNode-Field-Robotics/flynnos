---
id: comment
kind: mcp-tool
summary: Add comments (append-only, one or many)
spec_hash: 939f7181a50ab7c4
---

# comment

Adds a note to an item (or many) without editing anything.

```
comment {"id": "T-12", "body": "Blocked on the schema.", "idempotency_key": "k-aa11bb22"}
```

Why: Notes are append-only, so they never conflict with another writer.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
