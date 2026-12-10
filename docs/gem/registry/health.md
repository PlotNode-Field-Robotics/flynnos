---
id: @health
kind: registry
summary: `get` registry @health
spec_hash: 7aa4c8c8a8ac5ecd
---

# @health

`get @health` is the "Up" list: one entry for every thing FlynnOS checks (a plugin device or a plain networked machine), worst problem first. It needs the `devices:read` scope. If a connector gets `not_permitted` with `needs_scope`, only the owner can add it: reconnect the connector so a consent page opens and tick `devices:read`, or on the box run `flynnosd grants pending`, then `flynnosd grants approve <display id> --scopes "<every scope to keep> devices:read"`; nothing is granted automatically.

```
get {"ids": ["@health"]}
get {"ids": ["@health/ha-yellow"]}
```

Each entry has `state` (`down`, `key_failed`, `stale`, `updating`, `unknown`, `up`, `off`), the `word` Flynn sees (Up, Down, Key failed, Stale, Updating, Checking, Off), `why` when it is not Up ("connection refused", "last good reading 12m ago"), `failed_level` (reachable, logged_in, doing_job or fresh), `latency_ms`, `version`, and ages in seconds: `checked_s_ago`, `seen_s_ago`, `changed_s_ago`. The top level has `worst` (the worst state among checked targets), `checked` and `off`. `@system` carries the same list as its `up` field.

Why: ask this before touching a device, and when a read fails. Claude and Grok see the same line Flynn sees in PORTAL's System panel. It reads the last result; it never contacts a device itself. Targets are switched on in `flynnos.toml` (see `[[target]]`).
