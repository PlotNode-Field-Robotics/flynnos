---
id: flynnosd.sextant.stale_after_events
kind: config-key
summary: flynnosd config key `sextant.stale_after_events`
spec_hash: 246f20a7ad215984
---

# flynnosd.sextant.stale_after_events

`[sextant] stale_after_events` is how many events by others since a session's cursor make it stale (reason `stale_drift`). 1 to 1000000, default 200.

```toml
[sextant]
stale_after_events = 200
```
