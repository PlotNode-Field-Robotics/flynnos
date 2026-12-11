---
id: resolver.ttl_s
kind: config-key
summary: resolver config key `ttl_s`
spec_hash: 0f32d1d2490f7bb4
---

# resolver.ttl_s

`[resolver] ttl_s` is the time to live, in seconds, on every answer: 1 to 3600, default 60.

```toml
[resolver]
ttl_s = 300
```

Why: short, because the address belongs to ARCADE and may change; clients then pick up a change within a minute.
