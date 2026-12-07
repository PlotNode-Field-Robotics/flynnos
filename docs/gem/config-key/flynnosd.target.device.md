---
id: flynnosd.target[].device
kind: config-key
summary: flynnosd config key `target[].device`
spec_hash: 936b7d097c625ce7
---

# flynnosd.target[].device

`[[target]] device` ties the target to a `[[device]]`, so its plugin can answer the deeper levels: logged in, doing its job and data fresh.

```toml
[[target]]
id = "ha-yellow"
device = "ha"
```

Without it only reachability is checked. A device that does not exist is a config error.
