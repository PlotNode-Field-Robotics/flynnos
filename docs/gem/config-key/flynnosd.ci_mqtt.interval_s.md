---
id: flynnosd.ci_mqtt.interval_s
kind: config-key
summary: flynnosd config key `ci_mqtt.interval_s`
spec_hash: 4bbf98911e85cf1b
---

# flynnosd.ci_mqtt.interval_s

How many seconds pass between reads of PERISCOPE's saved state and publishes to the broker. 15 to 3600, default 60.

Example:

```toml
interval_s = 60
interval_s = 30
```

Reading more often than PERISCOPE polls GitHub (its own `interval_s`) only repeats the same numbers; it does not make them fresher and costs no GitHub requests.

Why: A minute is fresh enough for a build status and light on the broker.
