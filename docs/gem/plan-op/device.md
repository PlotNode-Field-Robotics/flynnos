---
id: device
kind: plan-op
summary: Run an action on a device, such as a Home Assistant change, with a recorded reason
spec_hash: 467a9b20cc46cb5f
---

# device

Runs one action of a device plugin: a read, a config change or a service step. It is the one op that acts outside the ledger, so it has its own plan.

## What it needs

- `device`: the device id. `get @devices` lists them.
- `action`: the op name the device offers. `get @device/<id>/ops` lists them, with their arguments.
- `args`: an object, as that action asks. Default `{}`.
- `why`: required. One line, up to 200 characters, no control characters. It is recorded.

No other key is allowed. A plan holds 1 to 20 device ops and nothing else: device ops and item ops go in separate plans. The caller needs the device scope the action asks for.

## What comes back

`plan` returns a `plan_id` and one step per op: `risk`, `scope`, `summary`, `details`, `undoable`, `why`, and a `flag` on a service step (R2: may interrupt the device or be hard to reverse). Plans last 10 minutes. `apply` runs the steps in order and stops at the first failure: it is not all or nothing, and the result says how many ran. Each write leaves an intent record before it runs and an outcome record after. Send the same `apply` again with the same key and nothing runs: you get the first outcome, a failure included, with `replayed: true`. While the first call still runs, the answer is `in_progress: true` with the numbers of the `intents` written so far: do not plan again, ask again a little later. When a write timed out, or the server stopped while it ran, the outcome is `unknown`: the change may still be running or may have run, so check the device before trying again. Read ops (R0) may go straight to `apply` with `ops`.

## When it fails

- `not_supported`: this box has no devices, a plan mixes device and item ops, a secret action (the secrets tools handle those), or the door the action needs is not configured.
- `not_found`: no such device or action.
- `not_permitted`: the caller's grant lacks the scope, or the action is for local callers only.
- `invalid_argument`: bad `args` (the fix names the arguments), or `why` missing or too long.
- `too_many`: the action's rate limit.
- `plan_expired`, `plan_not_found`: plan again.

## Example

```
{"op":"device","device":"ha","action":"ha.dashboard.set","args":{"card":"solar"},"why":"add a solar card"}
```

## See also

- [@devices](../registry/devices.md): the list of devices
- [@device](../registry/device.md): one device and its actions
- [plan](../mcp-tool/plan.md): preview first
