---
id: flynnosd.target[].stale_after_s
kind: config-key
summary: flynnosd config key `target[].stale_after_s`
spec_hash: 917675604aba01e5
---

# flynnosd.target[].stale_after_s

`[[target]] stale_after_s` is how old the last good reading may get before the target shows Stale.

```toml
[[target]]
id = "ha-yellow"
device = "ha"
stale_after_s = 600
```

30 to 604800. Only a plugin that reports the age of its last good reading can be Stale (EG4 numbers unchanged for 10 minutes is the case this exists for).
