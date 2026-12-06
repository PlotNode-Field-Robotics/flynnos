---
id: apply
kind: mcp-tool
summary: Apply a plan (all or nothing)
spec_hash: 96d2e898193abc18
---

# apply

Runs a plan made by `plan`, once, under an idempotency key.

```
apply {"plan_id": "pl-7", "key": "restart-ssh-1"}
```

Device ops run one at a time in order and stop at the first failure. Each write takes the device's hold, records an intent and an outcome in the ledger (arguments masked, secrets never stored), saves a snapshot first, and respects the op's rate limit. Reads leave no record. If an op times out the device stays held until the hold's time is up, since the job may still be running. Scopes are checked again at apply.
