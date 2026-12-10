---
id: flynnosd.ha_read.tile[].entities
kind: config-key
summary: flynnosd config key `ha_read.tile[].entities`
spec_hash: 71b374e2968fdd85
---

# flynnosd.ha_read.tile[].entities

The allowlist for one tile: the Home Assistant entity ids it may show. Only these ever cross from Home Assistant. Anything else is dropped at the door, and a tile with none listed shows nothing.

Example:

```toml
[[ha_read.tile]]
id = "power"
entities = [
  "sensor.battery_percent",
  { id = "sensor.solar_power", label = "Solar" },
]
```

Each entry is a plain entity id (`domain.object_id`, lower case) or `{ id, label }` with the name to show. At most 8 per tile and 64 in all. Only the state, the unit and the time it changed are kept, as outside data; a tile without a fresh value shows stale or unknown, never a made-up number.

Why: Home Assistant knows about doors, locks and cameras. The Home tiles should show a few named facts and nothing else, so what crosses is a list you wrote.
