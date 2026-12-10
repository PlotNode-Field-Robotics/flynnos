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

What it publishes is one Home Assistant device, **ARCADE FlynnOS**, made by MQTT discovery. Besides service and backup health it carries five summary sensors, counts and one date only (never a ticket's title or text):

- **Needs you**: open tickets waiting on you.
- **Due today** and **Overdue**: open tickets by their due date, in your home time zone.
- **Next due**: the earliest due date of an open ticket that is not yet overdue, or unknown when there is none.
- **Backup age**: hours since the newest Sea backup, or unknown when there has never been one.

An unknown shows as "unknown" in Home Assistant, never as 0. It only publishes; it never subscribes to anything.

In `flynnos.toml` it sits under `[service.ha_export]`. Changing it needs a restart of flynnosd.

Why: You usually want to keep an eye on ARCADE from Home Assistant when you are not using FlynnOS for a day or two. Off by default means a fresh install never talks to a broker you did not name.
