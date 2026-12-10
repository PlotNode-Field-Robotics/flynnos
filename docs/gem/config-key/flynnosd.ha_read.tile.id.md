---
id: flynnosd.ha_read.tile[].id
kind: config-key
summary: flynnosd config key `ha_read.tile[].id`
spec_hash: ff7287a429f5cdc9
---

# flynnosd.ha_read.tile[].id

The short name of one tile in `[[ha_read.tile]]`. It is how the Portal tells tiles apart.

Example:

```toml
[[ha_read.tile]]
id = "power"
label = "Power"
entities = ["sensor.battery_percent"]
```

1 to 32 of `a-z`, `0-9`, `_` and `-`. Each id may be used once. At most 16 tiles.

Why: A new tile is a config edit, not code (the tile list lives in the config).
