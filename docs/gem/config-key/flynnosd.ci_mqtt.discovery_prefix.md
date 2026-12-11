---
id: flynnosd.ci_mqtt.discovery_prefix
kind: config-key
summary: flynnosd config key `ci_mqtt.discovery_prefix`
spec_hash: cf54cf48024399f3
---

# flynnosd.ci_mqtt.discovery_prefix

Home Assistant's MQTT discovery prefix. Default `homeassistant`, which is what Home Assistant listens on unless you changed it. The sensors are announced at `<prefix>/sensor/<node>/<object>/config`, one node (one Home Assistant device) per repository.

Example:

```toml
discovery_prefix = "homeassistant"
```

Why: Only if you changed the prefix in Home Assistant's MQTT settings do you need to change this.
