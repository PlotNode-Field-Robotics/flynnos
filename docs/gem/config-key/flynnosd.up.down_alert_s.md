---
id: flynnosd.up.down_alert_s
kind: config-key
summary: flynnosd config key `up.down_alert_s`
spec_hash: e8a83e0c48e865f6
---

# flynnosd.up.down_alert_s

`[up] down_alert_s` is how long an *important* target may stay Down, Key failed or Stale before it appears in "waiting on Flynn".

```toml
[up]
down_alert_s = 120
```

30 to 86400, default 300. A target can override it with its own `down_alert_s`. The question closes by itself when the target is Up again.
