---
id: apply
kind: mcp-tool
summary: Apply a plan (all or nothing)
spec_hash: ac63ba37413d8586
---

# apply

Runs a plan made by `plan`, once, under an idempotency key.

```
apply {"plan_id": "pl-7", "key": "restart-ssh-1"}
```

Device ops run one at a time in order and stop at the first failure. Each write takes the device's hold, records an intent and an outcome in the ledger (arguments masked, secrets never stored), saves a snapshot first, and respects the op's rate limit. Reads leave no record. If an op times out the device stays held until the hold's time is up, since the job may still be running. Scopes are checked again at apply.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Freshness gate: `apply` is gated, on the plan's items (or the ids named in inline ops). An `apply` of only `mark_seen` or read-only device ops is not a write to items and is never gated. Where the server runs the gate in `enforce`, a call without a good `session`, with a session that has not briefed for `stale_after_min` minutes or is `stale_after_events` events behind, or that touches an item with an unacknowledged safety retraction, is refused with `orient_required` and nothing is written; the refusal carries a briefing that counts as your orient, so retry once with the `session` it names (a safety retraction needs `brief` with `reconcile.ack` first). In `warn` (the default) the write goes through and the footer says `gate:warn(<reasons>)`; in `off` nothing is checked. Humans, read-only connections and `exempt_agents` are never gated.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; `structured_content` is unchanged.
