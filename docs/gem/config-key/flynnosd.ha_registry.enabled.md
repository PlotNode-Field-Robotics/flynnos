---
id: flynnosd.ha_registry.enabled
kind: config-key
summary: flynnosd config key `ha_registry.enabled`
spec_hash: fa7bb4660c1c909c
---

# flynnosd.ha_registry.enabled

Turns on reading Home Assistant's device, area and floor registries. Off by default; nothing connects while it is false.

Example:

```toml
[ha_registry]
enabled = true
```

Read-only. Each device with no asset yet is suggested as an unconfirmed asset for Flynn to confirm by swipe, and floors and areas are imported as places once. Needs host, port and token_file.

Why: Suggestions and a places import are useful, but Home Assistant should not be contacted until you have set up the token on purpose.
