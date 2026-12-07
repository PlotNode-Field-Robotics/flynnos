---
id: flynnosd.up.backoff_max_s
kind: config-key
summary: flynnosd config key `up.backoff_max_s`
spec_hash: 4b27bc30f6d2f8ea
---

# flynnosd.up.backoff_max_s

`[up] backoff_max_s` is the longest gap between checks while a target is down: the gap doubles from `interval_s` up to this.

```toml
[up]
backoff_max_s = 600
```

30 to 900, default 300, never less than `interval_s`. Backing off keeps a dead device from being poked every half minute; it drops back to normal on the first good answer.
