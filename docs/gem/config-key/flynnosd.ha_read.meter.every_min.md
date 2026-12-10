---
id: flynnosd.ha_read.meter[].every_min
kind: config-key
summary: flynnosd config key `ha_read.meter[].every_min`
spec_hash: 3b95ec37984801c0
---

# flynnosd.ha_read.meter[].every_min

How often, at the most, this meter writes a new reading, in minutes. It is the pace of the ledger, not of Home Assistant (which keeps sending its values).

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
every_min = 360    # at most one reading every 6 hours
```

A whole number of minutes from 15 to 10080 (a week), optional, default 60. It counts from the last reading in the ledger, including one from before a restart, so a restart does not bring an early one. After a start the first value only starts the watching and writes nothing, unless the meter has no reading at all yet (then that value is the first reading). Later values are written once `every_min` has passed since the last reading and the counter is at least `step` above it. Changing it needs a restart of flynnosd.

Why: A due date does not need a reading a minute, and the ledger is a record people read. Capping the pace keeps it short and keeps a chatty entity from filling it.
