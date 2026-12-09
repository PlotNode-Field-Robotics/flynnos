---
id: flynnosd.sextant.drift_quiet
kind: config-key
summary: flynnosd config key `sextant.drift_quiet`
spec_hash: 8b736afa8e7eb743
---

# flynnosd.sextant.drift_quiet

`[sextant] drift_quiet` is the drift count the footer stays quiet below; at or above it the footer shows `drift:N`. 1 to 1000000, default 20.

```toml
[sextant]
drift_quiet = 20
```
