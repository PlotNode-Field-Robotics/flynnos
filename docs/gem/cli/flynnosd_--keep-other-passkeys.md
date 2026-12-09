---
id: flynnosd --keep-other-passkeys
kind: cli
summary: flynnosd flag --keep-other-passkeys
spec_hash: ee3dedf21a135591
---

# flynnosd --keep-other-passkeys

Belongs to `flynnosd owner portal-enrol-link --recovery`. Keeps the passkeys that already exist and only adds the new one; every other session is still signed out.

```
sudo flynnosd owner portal-enrol-link --recovery --keep-other-passkeys
```

Use it to add a second device when nothing is lost. Without `--recovery` the command refuses the flag (a first-passkey link has no other passkeys to keep).
