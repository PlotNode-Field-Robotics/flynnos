---
id: @health
kind: registry
summary: The "Up" list: what FlynnOS checks and whether each thing is up
spec_hash: 7aa4c8c8a8ac5ecd
---

# @health

The "Up" list: one entry for each thing FlynnOS checks (a plugin device or a plain networked machine), worst problem first. Ask it before you touch a device, and when a read fails. It reads the last result and never contacts a device itself.

## What comes back

`get {"ids":["@health"]}` gives `targets`, `worst` (the worst state among checked targets), `checked` and `off`. `get {"ids":["@health/ha-yellow"]}` gives one entry. An entry has:

- `id`, `name`, `important` and `device` or `asset` when it has one;
- `state`: `down`, `key_failed`, `stale`, `updating`, `unknown`, `up` or `off`, and `word`, what Flynn sees (Down, Key failed, Stale, Updating, Checking, Up, Off);
- `why` when it is not up, such as "connection refused";
- `failed_level`: `reachable`, `logged_in`, `doing_job` or `fresh`;
- `latency_ms`, `version`, `failures_in_a_row`;
- `checked_s_ago`, `seen_s_ago` and `changed_s_ago`, ages in seconds.

[system](../registry/system.md) carries the same list in its `up` field. Targets are switched on in `flynnos.toml`, under `[[target]]`.

It needs the `devices:read` scope on top of read. Without it the call is refused `not_permitted` with `needs_scope`. Only the owner can add the scope: reconnect the connector so a consent page opens, or on the box run `flynnosd grants pending` and `flynnosd grants approve`. Nothing is granted automatically.

## Example

```
get {"ids": ["@health"]}
get {"ids": ["@health/ha-yellow"]}
```

## See also

- [devices](../registry/devices.md): what can be acted on
- [system](../registry/system.md): the box's own readings
- [flynnosd grants](../command/flynnosd_grants.md): how a scope is granted
