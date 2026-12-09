---
id: flynnosd.ha_export.enabled
kind: config-key
summary: flynnosd config key `ha_export.enabled`
spec_hash: f243ee5fe3c4e09c
---

# flynnosd.ha_export.enabled

Turns the Home Assistant status publisher on. It is off by default, and while it is off nothing connects anywhere.

Example:

```toml
[ha_export]
enabled = true
host = "mqtt.example"
```

In `flynnos.toml` it sits under `[service.ha_export]`. Changing it needs a restart of flynnosd.

Why: You usually want to keep an eye on ARCADE from Home Assistant when you are not using FlynnOS for a day or two. Off by default means a fresh install never talks to a broker you did not name.
