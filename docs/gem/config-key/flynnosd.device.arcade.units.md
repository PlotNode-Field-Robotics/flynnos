---
id: flynnosd.device[].arcade.units
kind: config-key
summary: flynnosd config key `device[].arcade.units`
spec_hash: 37fa6825b84ab18f
---

# flynnosd.device[].arcade.units

`[device.arcade] units` is the allowlist of the narrow tools: the only systemd units `arcade.logs.tail` and `arcade.service.status` may name. A unit that is not on it is refused before anything runs, with `not_permitted`.

```toml
[[device]]
id = "arcade"
plugin = "arcade"
[device.arcade]
units = ["flynnosd.service", "flynnos-preview.service", "sea-backup.service"]
```

Each entry is a full unit name with its type (`.service`, `.timer`, `.socket`), up to 32 of them, no repeats. Without the key the list is FlynnOS's own units: flynnosd, flynnos-preview (service and socket), flynnos-periscope, flynnos-copy (service and timer) and sea-backup (service and timer).

Why a list: the tools are for checking on FlynnOS, not a way to read anything on the box. Adding a unit is Flynn's call, made with `flynnos apply`.
