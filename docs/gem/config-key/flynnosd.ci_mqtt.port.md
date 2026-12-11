---
id: flynnosd.ci_mqtt.port
kind: config-key
summary: flynnosd config key `ci_mqtt.port`
spec_hash: 5a0a81175307867c
---

# flynnosd.ci_mqtt.port

The broker's TCP port. Default 1883, the usual plain MQTT port.

Example:

```toml
port = 1883
port = 1884
```

Why: Most brokers use 1883; a different one only matters if you moved it.
