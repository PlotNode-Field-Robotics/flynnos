---
id: flynnosd.ci_mqtt.topic_prefix
kind: config-key
summary: flynnosd config key `ci_mqtt.topic_prefix`
spec_hash: da4bb75a4fcde349
---

# flynnosd.ci_mqtt.topic_prefix

Where the published topics live. Each repository's state is `<prefix>/<repo>/state` and the availability topic is `<prefix>/availability`. Default `flynnos/ci`. No `+` or `#`, no empty level, not starting with `$`.

Example:

```toml
topic_prefix = "flynnos/ci"
topic_prefix = "home/arcade/ci"
```

Why: Keeps CI topics apart from other things on the same broker, and from the ARCADE status topics of `[ha_export]`.
