---
id: flynnosd.ha_read.meter[].step
kind: config-key
summary: flynnosd config key `ha_read.meter[].step`
spec_hash: bc6e757d833e0ca4
---

# flynnosd.ha_read.meter[].step

How much the counter has to rise past the last reading before a new reading is worth writing. It keeps the ledger from filling with tiny changes.

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
step = 5           # a new reading only once 5 more hours have run
```

A number above 0 (1e-9 to 1e9), optional, default 1. It is in the meter's unit, after `scale`. A rise smaller than `step` over the last reading in the ledger writes nothing; the next sample is compared again, so the rise adds up until it is big enough. A value lower than the last reading is never recorded, whatever the step. Changing it needs a restart of flynnosd.

Why: A pump that runs a few minutes a day would otherwise add a row every hour. One reading per hour or per few hours is enough for a due date.
