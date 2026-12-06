---
id: flynnosd ca init
kind: cli
summary: flynnosd ca init
spec_hash: 74ab06b864f05415
---

# flynnosd ca init

Makes the SSH certificate authority key, once. FlynnOS signs a short-lived (15 minute) certificate for every ssh operation on a managed host, so no long-lived key is ever on those hosts.

```
flynnosd ca init
```

The key sits in `<data>/secrets/ca/` and is never exported. It refuses to replace an existing key. Run it as the service's user.
