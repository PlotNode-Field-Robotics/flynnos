---
id: flynnosd.ha_registry.host
kind: config-key
summary: flynnosd config key `ha_registry.host`
spec_hash: 628839c42c5f2876
---

# flynnosd.ha_registry.host

Home Assistant's host name or address for the registry read (plain ws, LAN only).

Example:

```toml
[ha_registry]
host = "ha.example"
```

Required when enabled. Letters, digits and . - _ : only.

Why: The registry read uses its own connection settings so it can use its own token.
