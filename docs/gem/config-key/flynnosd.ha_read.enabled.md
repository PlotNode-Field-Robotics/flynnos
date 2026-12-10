---
id: flynnosd.ha_read.enabled
kind: config-key
summary: flynnosd config key `ha_read.enabled`
spec_hash: 26649cedfcc7decf
---

# flynnosd.ha_read.enabled

Turns the Home Assistant read path for the Portal tiles on. It is off by default, and while it is off (or while no entity is listed) nothing connects anywhere and the Home tiles show nothing.

Example:

```toml
[ha_read]
enabled = true
host = "ha.example"
port = 80
token_file = "/etc/flynnos/ha-read-token"
```

In `flynnos.toml` it sits under `[service.ha_read]`. Changing it needs a restart of flynnosd. It only reads: the one connection sends the login, a subscription to the listed entities and a keep-alive ping, and nothing else. The `[[ha_read.meter]]` counters (hours written onto a maintenance meter) use this same connection and are off with it.

Why: The Portal draws its own tiles from the same Home Assistant data (F-073). Off by default means a fresh install never talks to a Home Assistant you did not name.
