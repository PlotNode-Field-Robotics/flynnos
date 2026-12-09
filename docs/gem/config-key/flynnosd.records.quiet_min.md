---
id: flynnosd.records.quiet_min
kind: config-key
summary: flynnosd config key `records.quiet_min`
spec_hash: 10e5b7bc28e72282
---

# flynnosd.records.quiet_min

`[records] quiet_min` is how many minutes a session must make no call before the daemon writes its one mechanical checkpoint (what it changed, the marker range, open loops). Whole number from 1 to 10080; default 30. A session that only read never gets one.

```toml
[records]
quiet_min = 45
```

Why: a checkpoint is a note for the next session; waiting for quiet keeps one note per stretch of work.
