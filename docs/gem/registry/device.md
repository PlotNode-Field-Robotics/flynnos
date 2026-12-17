---
id: @device
kind: registry
summary: One device: its doors, its ops and how risky each op is
spec_hash: 517e2071e4dea982
---

# @device

Shows one device, its list of ops, or one op in full. Read an op before you plan it: it tells you the risk, the arguments and whether it can be undone. It never contacts the device.

## What comes back

Three forms, by what follows `@device/`:

- `@device/<id>`: `id`, `plugin`, `doors` (each with `door`, `via` and whether it is `configured`), `credentials` (the names of credentials only, never their values), `ops` (a count), `groups` (each with its `ops` count and `risks`) and `next`.
- `@device/<id>/ops`: `device`, `count` and `ops`, each with `op`, `risk`, `door` and a `hint`.
- `@device/<id>/ops/<op>`: `device`, `op`, `version`, `door`, `risk`, `scope` (the scope needed to run it), `preview_writes`, `undoable`, `min_interval_s` (the rate limit), `summary` and `args`.

A machine of the device list is found by its id or name (`@device/DV-7`, `@device/nuc`, any case) when no plugin device has that id: its row as in [devices](../registry/devices.md), with `addresses`, `notes` and `next` (the tool that works on it).

It needs the `devices:read` scope on top of read, as for [devices](../registry/devices.md). An unknown device or op is listed under `not_found`.

## Example

```
get {"ids": ["@device/nuc", "@device/nuc/ops/host.service.restart"]}
```

## See also

- [devices](../registry/devices.md): the list of devices
- [device](../plan-op/device.md): plan an op on a device
- [health](../registry/health.md): whether the device is up
