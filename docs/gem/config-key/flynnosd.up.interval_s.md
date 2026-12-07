---
id: flynnosd.up.interval_s
kind: config-key
summary: flynnosd config key `up.interval_s`
spec_hash: de3ae5c6906e9a53
---

# flynnosd.up.interval_s

`[up] interval_s` is how many seconds pass between checks of a target that is healthy.

```toml
[up]
interval_s = 45
```

30 to 60, default 30. A longer gap means a slower alarm; a shorter one is not allowed so a flapping device cannot be hammered (F-046.5).
