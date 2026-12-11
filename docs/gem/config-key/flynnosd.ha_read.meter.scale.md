---
id: flynnosd.ha_read.meter[].scale
kind: config-key
summary: flynnosd config key `ha_read.meter[].scale`
spec_hash: 6287d8bda8d05c90
---

# flynnosd.ha_read.meter[].scale

The number Home Assistant's value is multiplied by to get the meter's unit. It is how a counter in seconds becomes hours.

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"   # seconds, in Home Assistant
asset = "AS-1"
meter = "runtime"
unit = "h"
scale = 0.000277778                 # 1 / 3600: seconds to hours
```

A decimal number above 0 (1e-9 to 1e9), optional, default 1 (the value is used as it is). The result is kept to 6 decimals and a whole number is written as a whole number; a result above 1e9 is taken as a wrong `scale` and not recorded. The step and the pace (`step`, `every_min`) are in the meter's unit, after this multiplication. Changing it needs a restart of flynnosd.

Why: Home Assistant counters come in seconds, minutes, kWh or hours, and a service interval is set in one unit. Doing the arithmetic once in the config means a reading in the ledger is the same unit as the rest of the meter.
