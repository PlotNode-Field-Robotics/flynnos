---
id: flynnosd.ci_mqtt.username
kind: config-key
summary: flynnosd config key `ci_mqtt.username`
spec_hash: 5721651d9f69b0ac
---

# flynnosd.ci_mqtt.username

The broker login. The password is not here: it comes from `password_file`.

Example:

```toml
username = "flynnos-ci"
```

Why: A separate broker user for CI lets you give it publish rights on its own topics only, and revoke it without touching anything else.
