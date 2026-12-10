---
id: flynnosd.notify.ha_event_entity
kind: config-key
summary: flynnosd config key `notify.ha_event_entity`
spec_hash: a91432b4725b0501
---

# flynnosd.notify.ha_event_entity

The Home Assistant entity that carries FlynnOS's alert event. The phone automation listens to it. The default matches what the FlynnOS MQTT export creates, so you rarely set this.

Example:

```toml
[notify]
ha_event_entity = "event.arcade_flynnos_alert"
ha_event_entity = "event.my_flynnos_alert"
```

It must start with `event.`, then letters a to z, digits and `_` (up to 64). Change it only if you renamed the entity in Home Assistant.

Why: Home Assistant makes the entity id from the device and entity names, and you can rename it. Keeping it in config means a rename does not need a new FlynnOS build.
