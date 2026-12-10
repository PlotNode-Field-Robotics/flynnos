---
id: flynnosd.ha_read.meter[].meter
kind: config-key
summary: flynnosd config key `ha_read.meter[].meter`
spec_hash: 291bd8bca8963b00
---

# flynnosd.ha_read.meter[].meter

The name of the meter on that asset the readings are written to, like `runtime` for the hours of a pump.

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
```

A meter name, required: `a-z`, `0-9` and `-`, up to 40, the same name you gave the meter when you added it to the asset. The meter has to exist already, as a counter (hours, miles, starts); FlynnOS never adds one, and a name the asset does not have is one log line and a retry every 6 hours. One asset and meter pair takes one entity. Changing the key needs a restart of flynnosd.

Why: An asset can have several meters (hours, starts, miles) with their own service intervals. The name says which one this counter is, so the right due date moves.
