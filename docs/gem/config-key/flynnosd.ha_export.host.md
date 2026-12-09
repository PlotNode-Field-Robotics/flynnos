---
id: flynnosd.ha_export.host
kind: config-key
summary: flynnosd config key `ha_export.host`
spec_hash: 26b2338a61e3fbd1
---

# flynnosd.ha_export.host

The MQTT broker the publisher sends to: a host name or an address. Required once `enabled` is true.

Example:

```toml
host = "mqtt.example"
host = "mqtt.lan"
```

The link is plain MQTT with no TLS, meant for a broker on your own LAN. Do not point it across the internet.

Why: The broker is usually the Mosquitto add-on of Home Assistant. FlynnOS publishes to it and Home Assistant reads from it, so FlynnOS never needs a Home Assistant login.
