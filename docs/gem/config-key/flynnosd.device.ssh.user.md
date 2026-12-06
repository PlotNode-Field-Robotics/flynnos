---
id: flynnosd.device[].ssh.user
kind: config-key
summary: flynnosd config key `device[].ssh.user`
spec_hash: 784a954bb4f9e2ee
---

# flynnosd.device[].ssh.user

`[device.ssh] user` is the login the certificates are for; the device maps the principals `<id>-ops` and `<id>-logs` to it. Default `flynnos`.

```toml
user = "flynnos"
```

A lower-case login name (letters, digits, `_`, `-`). It should be a normal account with no shell access of its own: the forced command is all it can run.
