---
id: flynnosd.target[].down_alert_s
kind: config-key
summary: flynnosd config key `target[].down_alert_s`
spec_hash: 2e73b00fcad842b8
---

# flynnosd.target[].down_alert_s

`[[target]] down_alert_s` sets this target's own delay before it is raised in "waiting on Flynn", instead of `[up] down_alert_s`.

```toml
[[target]]
id = "ha-yellow"
down_alert_s = 120
```

30 to 86400. Only matters for an important target.
