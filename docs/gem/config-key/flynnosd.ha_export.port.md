---
id: flynnosd.ha_export.port
kind: config-key
summary: flynnosd config key `ha_export.port`
spec_hash: fffb696f40d567d8
---

# flynnosd.ha_export.port

The broker's TCP port. Default 1883, the usual plain MQTT port.

Example:

```toml
port = 1883
port = 1884
```

Why: Most brokers use 1883; a different one only matters if you moved it.
