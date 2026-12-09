---
id: flynnosd.records.handoff_expire_h
kind: config-key
summary: flynnosd config key `records.handoff_expire_h`
spec_hash: 2654db17182ab589
---

# flynnosd.records.handoff_expire_h

`[records] handoff_expire_h` is how many hours an open handoff stays open before it is shown as expired. Nothing is deleted. Whole number from 1 to 8760; default 72.

```toml
[records]
handoff_expire_h = 24
```
