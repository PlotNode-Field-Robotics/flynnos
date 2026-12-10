---
id: comment
kind: mcp-tool
summary: Add comments (append-only, one or many)
spec_hash: 9942cf38ddc338d6
---

# comment

Adds a note to an item (or many) without editing anything.

```
comment {"id": "T-12", "body": "Blocked on the schema.", "idempotency_key": "k-aa11bb22"}
```

Why: Notes are append-only, so they never conflict with another writer.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Freshness gate: `comment` is gated, on the item(s) commented. Where the server runs the gate in `enforce`, a call without a good `session`, with a session that has not briefed for `stale_after_min` minutes or is `stale_after_events` events behind, or that touches an item with an unacknowledged safety retraction, is refused with `orient_required` and nothing is written; the refusal carries a briefing that counts as your orient, so retry once with the `session` it names (a safety retraction needs `brief` with `reconcile.ack` first). In `warn` (the default) the write goes through and the footer says `gate:warn(<reasons>)`; in `off` nothing is checked. Humans, read-only connections and `exempt_agents` are never gated.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

A batch is all or nothing under one key: one bad id or body refuses all of them and names each problem, and the same item may appear more than once. Comments are never locked.

The result carries a write receipt in `data.receipt` (seq range, full record hash, tree size, checkpoint reference); see `apply`.
