---
id: flynnosd.ha_registry.every_min
kind: config-key
summary: flynnosd config key `ha_registry.every_min`
spec_hash: 0bf6d0030e8134f1
---

# flynnosd.ha_registry.every_min

Minutes between looks for new Home Assistant devices to suggest. Default 360.

Example:

```toml
[ha_registry]
every_min = 60
```

A whole number from 5 to 10080. A device that already has an asset (even an ignored one) is never suggested again, and at most 50 new suggestions are made per look.

Why: New devices show up in the review stack without hammering Home Assistant or flooding the stack.
