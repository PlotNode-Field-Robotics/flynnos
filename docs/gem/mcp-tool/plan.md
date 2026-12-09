---
id: plan
kind: mcp-tool
summary: Plan a batch of changes (preview, nothing is written)
spec_hash: 7de0b9b2b46049a6
---

# plan

Checks a batch of changes without making any, and returns a plan id to apply. Items are changed with the item ops; devices with `{"op": "device", "device": ..., "action": ..., "args": ..., "why": ...}`.

```
plan {"ops": [{"op": "device", "device": "nuc", "action": "host.service.restart",
               "args": {"unit": "ssh.service"}, "why": "it hung"}]}
```

A device op is judged by its own scope (`devices:write` for writes), previewed, and flagged when risky (R2: may interrupt the device). Secret changes (R3) and shell commands are refused here. Plans expire, belong to the agent that made them, and are used once.

Op shapes that are easy to get wrong: `create` takes `kind` and `fields`; `update` takes `id`, `expected_version` and `set`; `link` takes `from`, `type` and `to`; an op on many items takes `where` with a `filter` (and `"all": true` to select everything) instead of `id`. The description carries one short example of each.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.
