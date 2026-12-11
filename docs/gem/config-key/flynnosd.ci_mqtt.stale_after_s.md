---
id: flynnosd.ci_mqtt.stale_after_s
kind: config-key
summary: flynnosd config key `ci_mqtt.stale_after_s`
spec_hash: c1b8cf187f5729c0
---

# flynnosd.ci_mqtt.stale_after_s

How old a repository's last PERISCOPE poll may be before its data counts as stale. 60 to 86400, default 600, and at least twice `interval_s`. Freshness is decided per repository: a stale repository, or one whose last poll failed, publishes no state and its sensors are unavailable (its own availability topic says `offline`), while the other repositories carry on. An old colour is never passed off as live.

Example:

```toml
stale_after_s = 600
stale_after_s = 1800
```

Keep it a few times PERISCOPE's poll interval. The same number is the sensors' `expire_after`, so Home Assistant also marks them unavailable if the publisher itself stalls.

Why: A stopped PERISCOPE or a dead GitHub token should look like "unknown", not like "still green".
