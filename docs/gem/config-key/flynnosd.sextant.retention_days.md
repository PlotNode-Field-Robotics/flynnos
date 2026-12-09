---
id: flynnosd.sextant.retention_days
kind: config-key
summary: flynnosd config key `sextant.retention_days`
spec_hash: 6775c0e7604da256
---

# flynnosd.sextant.retention_days

`[sextant] retention_days` is how long the operational day files under `<data>/sextant/` are kept. Older ones are pruned at start and at each day roll. 1 to 3650, default 90.

```toml
[sextant]
retention_days = 90
```
