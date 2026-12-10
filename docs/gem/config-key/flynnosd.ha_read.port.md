---
id: flynnosd.ha_read.port
kind: config-key
summary: flynnosd config key `ha_read.port`
spec_hash: 134291962ad4da40
---

# flynnosd.ha_read.port

The port Home Assistant answers on. There is no default on purpose: the Yellow serves on 80, other installs on 8123.

Example:

```toml
[ha_read]
port = 80
```

A whole number from 1 to 65535, required when `enabled` is true.

Why: A hard-coded 8123 would silently fail on the Yellow. Writing the port down means the tiles go grey for a reason you can see in the config, not a guess.
