---
id: flynnosd.ha_read.meter[].unit
kind: config-key
summary: flynnosd config key `ha_read.meter[].unit`
spec_hash: 2e75d718a6fde523
---

# flynnosd.ha_read.meter[].unit

The unit the number is written in, like `h` for hours. It is a check, not a conversion: it has to be the same unit the meter already has.

Example:

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
unit = "h"
```

Text of 1 to 16 characters, optional. Left out, the reading simply takes the meter's own unit. Set, it must match the meter's unit exactly: if it does not, the ledger refuses the reading, one warning goes to the log, and the meter rests for 6 hours before it tries again. To change units (seconds to hours, say) use `scale`. Changing the key needs a restart of flynnosd.

Why: A counter in seconds written onto a meter in hours would be a wrong number that looks right. Writing the unit down means a mismatch is refused and said once, not recorded.
