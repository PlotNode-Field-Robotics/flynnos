---
id: claim
kind: mcp-tool
summary: Claim items (a lease) or renew one
spec_hash: f6ac42a06f0784a7
---

# claim

Takes a lease on items so nobody else changes them until it expires.

```
claim {"ids": ["T-12"], "idempotency_key": "k-1a2b3c4d"}
```

Why: Two agents on the same item would overwrite each other; a lease says who is working on it.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Freshness gate: `claim` is gated, on the item(s) claimed. Where the server runs the gate in `enforce`, a call without a good `session`, with a session that has not briefed for `stale_after_min` minutes or is `stale_after_events` events behind, or that touches an item with an unacknowledged safety retraction, is refused with `orient_required` and nothing is written; the refusal carries a briefing that counts as your orient, so retry once with the `session` it names (a safety retraction needs `brief` with `reconcile.ack` first). In `warn` (the default) the write goes through and the footer says `gate:warn(<reasons>)`; in `off` nothing is checked. Humans, read-only connections and `exempt_agents` are never gated.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

The same `idempotency_key` returns the same token while the lease lives; that memory is lost when the server restarts. A lapsed lease that someone else took is refused as `stale_generation`.

Lock refusals (FT-386): a `locked` problem in `error.problems` carries `holder`, `session`, `claim` (`cl-N`), `expires_ms`, `t_local` and `seconds_left` as fields; `error.held_by` (the first lock) appears only for `locked`. A refusal by a rule lists the rule ids in `error.rules`, never in `held_by`.

The result carries a write receipt in `data.receipt` (seq range, full record hash, tree size, checkpoint reference); see `apply`.
