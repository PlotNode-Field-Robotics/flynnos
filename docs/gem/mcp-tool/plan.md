---
id: plan
kind: mcp-tool
summary: Plan a batch of changes (preview, nothing is written)
spec_hash: f7171edc259ce0a3
---

# plan

Checks a batch of changes without making any, and returns a plan id to apply. Items are changed with the item ops; devices with `{"op": "device", "device": ..., "action": ..., "args": ..., "why": ...}`.

```
plan {"ops": [{"op": "device", "device": "nuc", "action": "host.service.restart",
               "args": {"unit": "ssh.service"}, "why": "it hung"}]}
```

A device op is judged by its own scope (`devices:write` for writes), previewed, and flagged when risky (R2: may interrupt the device). Secret changes (R3) and shell commands are refused here. Plans expire, belong to the agent that made them, and are used once.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Freshness gate: `plan` is gated once the planner has run, on the items the plan reads or writes; a refused plan returns no `plan_id`, and a good one remembers its targets so `apply` gates on the same items. Where the server runs the gate in `enforce`, a call without a good `session`, with a session that has not briefed for `stale_after_min` minutes or is `stale_after_events` events behind, or that touches an item with an unacknowledged safety retraction, is refused with `orient_required` and nothing is written; the refusal carries a briefing that counts as your orient, so retry once with the `session` it names (a safety retraction needs `brief` with `reconcile.ack` first). In `warn` (the default) the write goes through and the footer says `gate:warn(<reasons>)`; in `off` nothing is checked. Humans, read-only connections and `exempt_agents` are never gated.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; `structured_content` is unchanged.
