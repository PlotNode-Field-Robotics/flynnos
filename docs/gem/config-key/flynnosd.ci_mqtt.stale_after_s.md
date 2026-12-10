---
id: flynnosd.ci_mqtt.stale_after_s
kind: config-key
summary: flynnosd config key `ci_mqtt.stale_after_s`
spec_hash: 93a259f3ccaaccdd
---

# flynnosd.ci_mqtt.stale_after_s

How old PERISCOPE's newest poll may be before the data is treated as stale. 60 to 86400, default 600. Past that, the availability topic says `offline` (Home Assistant shows the sensors as unavailable) and no state is published, so an old colour is never passed off as live.

Example:

```toml
stale_after_s = 600
stale_after_s = 1800
```

Keep it a few times PERISCOPE's poll interval. The same number is the sensors' `expire_after`, so Home Assistant also marks them unavailable if the publisher itself stalls.

Why: A stopped PERISCOPE or a dead GitHub token should look like "unknown", not like "still green".
