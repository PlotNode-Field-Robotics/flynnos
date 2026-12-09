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
