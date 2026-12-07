---
id: flynnosd.up.timeout_ms
kind: config-key
summary: flynnosd config key `up.timeout_ms`
spec_hash: 5549aa8223304512
---

# flynnosd.up.timeout_ms

`[up] timeout_ms` is how long one connection attempt may take before the target counts as "timed out".

```toml
[up]
timeout_ms = 1500
```

200 to 10000, default 2000. Checks run one after another, so a long timeout on many dead targets makes a round slow.
