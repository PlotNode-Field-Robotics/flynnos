---
id: flynnosd.ha_read.meter[].asset
kind: config-key
summary: flynnosd config key `ha_read.meter[].asset`
spec_hash: 5d10d01bec68f654
---

# flynnosd.ha_read.meter[].asset

The asset that owns the meter these readings go on, by its id. It is the thing in the Assets list, like the pump or the mower, that you already added.

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"        # Pump A
meter = "runtime"
```

An asset id like `AS-1`, required. FlynnOS never creates an asset: it has to exist when a reading is written. If it is not there (or was deleted), the meter writes nothing, logs one line and tries again every 6 hours, so adding the asset later needs no restart. Changing the key needs a restart of flynnosd.

Why: A reading belongs to a thing someone owns and answers for. Naming an existing asset keeps the connector from inventing things; it only adds numbers to what you set up.
