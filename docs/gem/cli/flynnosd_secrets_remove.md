---
id: flynnosd secrets remove
kind: cli
summary: flynnosd secrets remove NAME
spec_hash: 4248c4d1fcbb8c4e
---

# flynnosd secrets remove

Deletes a secret.

```
flynnosd secrets remove ha.admin-token
```

The value is not forgotten at once: a tombstone keeps it masked for 7 days, because a value you just deleted is as sensitive as one you just rotated. A device that still names the removed secret fails with a clear error instead of running without it.
