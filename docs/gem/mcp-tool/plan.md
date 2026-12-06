---
id: plan
kind: mcp-tool
summary: Plan a batch of changes (preview, nothing is written)
spec_hash: 9fbab62d22a3bcc0
---

# plan

Checks a batch of changes without making any, and returns a plan id to apply. Items are changed with the item ops; devices with `{"op": "device", "device": ..., "action": ..., "args": ..., "why": ...}`.

```
plan {"ops": [{"op": "device", "device": "nuc", "action": "host.service.restart",
               "args": {"unit": "ssh.service"}, "why": "it hung"}]}
```

A device op is judged by its own scope (`devices:write` for writes), previewed, and flagged when risky (R2: may interrupt the device). Secret changes (R3) and shell commands are refused here. Plans expire, belong to the agent that made them, and are used once.
