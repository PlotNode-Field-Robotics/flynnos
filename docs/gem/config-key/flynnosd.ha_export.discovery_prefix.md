---
id: flynnosd.ha_export.discovery_prefix
kind: config-key
summary: flynnosd config key `ha_export.discovery_prefix`
spec_hash: e86f0e1ff0bb064e
---

# flynnosd.ha_export.discovery_prefix

Home Assistant's MQTT discovery prefix, where each entity's retained config is published. Default `homeassistant`, which is also Home Assistant's default.

Example:

```toml
discovery_prefix = "homeassistant"
```

Change it only if you changed it in Home Assistant's MQTT settings.

Why: The configs under this prefix are what make the device `ARCADE FlynnOS` and its sensors appear in Home Assistant by themselves.
