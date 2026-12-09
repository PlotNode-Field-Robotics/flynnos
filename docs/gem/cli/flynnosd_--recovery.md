---
id: flynnosd --recovery
kind: cli
summary: flynnosd flag --recovery
spec_hash: 42b20c811e228491
---

# flynnosd --recovery

Belongs to `flynnosd owner portal-enrol-link`. Makes a recovery link instead of the first-passkey link. Using it signs out every other session and, unless `--keep-other-passkeys` is given, removes every passkey that existed before the new one.

```
sudo flynnosd owner portal-enrol-link --recovery
```

Use it when a device is lost or stolen, or when no passkey works any more. Any other command refuses the flag.
