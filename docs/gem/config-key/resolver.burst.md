---
id: resolver.burst
kind: config-key
summary: resolver config key `burst`
spec_hash: 0f62804b531ef982
---

# resolver.burst

`[resolver] burst` is how many queries one source may send at once before `rate_per_s` applies: 1 to 1000, default 40.

```toml
[resolver]
burst = 40
```

A phone opening the Portal asks A and AAAA (and HTTPS) for a few names at once, so the burst is a little above that.

Why: so ordinary use is never throttled while a flood still is.
