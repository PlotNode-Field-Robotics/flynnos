---
id: flynnosd secrets edit
kind: cli
summary: flynnosd secrets edit NAME
spec_hash: 5f3b450602c30d17
---

# flynnosd secrets edit

Replaces a secret's value by hand (fixing a typo, say). The new value is read from standard input.

```
flynnosd secrets edit ha.admin-token
```

The old value is still masked for 7 days, so it cannot leak out of a device's own output by accident. Use `rotate` when the value is being changed on purpose because it may have been exposed: it also counts the rotation.
