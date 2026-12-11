---
id: flynnosd.ha_registry.port
kind: config-key
summary: flynnosd config key `ha_registry.port`
spec_hash: c566cbaf1ab3b387
---

# flynnosd.ha_registry.port

The port Home Assistant answers on. No default on purpose: the Yellow serves on 80, other installs on 8123.

Example:

```toml
[ha_registry]
port = 80
```

A whole number from 1 to 65535, required when enabled.

Why: A hard-coded 8123 would silently fail on the Yellow; writing the port down makes a failure easy to see.
