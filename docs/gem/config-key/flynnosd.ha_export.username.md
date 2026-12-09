---
id: flynnosd.ha_export.username
kind: config-key
summary: flynnosd config key `ha_export.username`
spec_hash: 487b9b278c632749
---

# flynnosd.ha_export.username

The login name for the broker. Leave it out for a broker that allows anonymous clients.

Example:

```toml
username = "flynnos"
```

The password is not here: it comes from `password_file`.

Why: A separate login for FlynnOS lets you give it publish-only rights on its own topics and take them away without touching anything else.
