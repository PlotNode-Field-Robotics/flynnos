---
id: flynnosd.ha_export.topic_prefix
kind: config-key
summary: flynnosd config key `ha_export.topic_prefix`
spec_hash: a6a9452f8f2df08d
---

# flynnosd.ha_export.topic_prefix

Where FlynnOS publishes its state: `<prefix>/state` every 60 seconds, `<prefix>/services` every 30 seconds and `<prefix>/availability` (online or offline, with a last will). Default `flynnos/arcade`.

Example:

```toml
topic_prefix = "flynnos/arcade"
topic_prefix = "home/arcade/flynnos"
```

Plain topic levels only: no `+` or `#`, no empty level, no leading or trailing `/`.

Why: A prefix keeps FlynnOS's topics apart from everything else on the broker, and lets you run a second box under another prefix.
