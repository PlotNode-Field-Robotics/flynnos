---
id: flynnosd.ha_read.meter[].entity
kind: config-key
summary: flynnosd config key `ha_read.meter[].entity`
spec_hash: ca8c0fdb4542d811
---

# flynnosd.ha_read.meter[].entity

The Home Assistant counter that feeds one maintenance meter: a run-time or odometer sensor whose number only ever goes up. Every so often FlynnOS reads its value and writes it as a new reading on the meter, so the "hours" are in the ledger without anyone typing them.

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
```

An entity id (`domain.object_id`, lower case, up to 200 characters), required. It is added to the `ha_read` allowlist (so it, with the entities on your tiles, is all that crosses from Home Assistant), and one entity feeds one meter (an entity listed twice is a config error). Pick a counter that only ever goes up. A value lower than the last reading is never recorded (a restarted counter is a person's decision: they record it on the meter with `reset: true`); FlynnOS says so once in the log and waits until the number is above the last reading again. `unavailable`, `unknown` and a value that is not fresh (the link is down) are skipped without a word; a state that is not a number (or is negative, or far too large) is skipped with one log line. No log line carries a value. Each reading is written as an outside reading by the `ha` connector with the entity id as its source, so a person's own reading is never replaced. Changing it needs a restart of flynnosd.

Why: Hours on a pump or a mower are what a service date hangs on, and nobody remembers to type them. The counter already exists in Home Assistant; naming it here lets the due date follow the real hours, and the reading says where it came from.
