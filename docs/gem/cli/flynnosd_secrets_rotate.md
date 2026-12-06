---
id: flynnosd secrets rotate
kind: cli
summary: flynnosd secrets rotate NAME [--generate]
spec_hash: 6b2337278c5c1935
---

# flynnosd secrets rotate

Replaces a secret's value as a rotation. The old value stays masked for 7 days, and the rotation is counted in `secrets list`.

```
printf '%s\n' "$NEW" | flynnosd secrets rotate ha.admin-token
flynnosd secrets rotate ha.admin-token --generate
```

With `--generate` FlynnOS makes a random 64-character value and prints it once; copy it into the device straight away, because it cannot be shown again.
