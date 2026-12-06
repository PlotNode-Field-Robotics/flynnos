---
id: flynnosd.device[].native.credential
kind: config-key
summary: flynnosd config key `device[].native.credential`
spec_hash: 3658110ac131868b
---

# flynnosd.device[].native.credential

`[device.native] credential` is the name of a secret in the store (see `flynnosd secrets add`) used to log in to the device. It is the name, never the value.

```toml
credential = "ha.admin-token"
```

A config file with a value in it would be copied and backed up; a name cannot leak anything. A name with no matching secret is refused at start.
