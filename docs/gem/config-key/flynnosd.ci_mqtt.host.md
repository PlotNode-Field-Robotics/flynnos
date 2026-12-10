---
id: flynnosd.ci_mqtt.host
kind: config-key
summary: flynnosd config key `ci_mqtt.host`
spec_hash: f9c70f907100b915
---

# flynnosd.ci_mqtt.host

The MQTT broker's host name or address, plain MQTT with no TLS (a LAN broker, such as Mosquitto on the Home Assistant box). Required when `enabled` is true.

Example:

```toml
host = "mqtt.example"
host = "broker.example"
```

Why: FlynnOS has to be told which broker to talk to; there is no sensible default.
