---
id: flynnosd.sextant.stale_after_min
kind: config-key
summary: flynnosd config key `sextant.stale_after_min`
spec_hash: b192d2b50893a8d8
---

# flynnosd.sextant.stale_after_min

`[sextant] stale_after_min` is how many minutes after its last brief a session counts as stale (reason `stale_time`). 1 to 10080, default 240.

```toml
[sextant]
stale_after_min = 240
```
