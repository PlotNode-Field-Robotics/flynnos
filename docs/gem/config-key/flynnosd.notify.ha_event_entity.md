---
id: flynnosd.notify.ha_event_entity
kind: config-key
summary: flynnosd config key `notify.ha_event_entity`
spec_hash: a91432b4725b0501
---

# flynnosd.notify.ha_event_entity

The Home Assistant entity that carries FlynnOS's alert event. The phone automation listens to it. The default is the name the FlynnOS alert event is expected to have in Home Assistant; if yours is named differently, set it here.

Example:

```toml
[notify]
ha_event_entity = "event.my_flynnos_alert"
```

It must start with `event.`, then letters a to z, digits and `_` (up to 64). Change it only if you renamed the entity in Home Assistant.

Why: Home Assistant makes the entity id from the device and entity names, and you can rename it. Keeping it in config means a rename does not need a new FlynnOS build.
