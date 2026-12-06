---
id: flynnosd.device[].ssh.host
kind: config-key
summary: flynnosd config key `device[].ssh.host`
spec_hash: 632f01b02d6999b0
---

# flynnosd.device[].ssh.host

`[device.ssh] host` is the host name or address FlynnOS connects to for the ssh door. Required for it.

```toml
[device.ssh]
host = "nuc.lan"
```

A leading `-`, a space or an `@` is refused. Add its host key to `[ssh] known_hosts`, and make sure the address is reachable under the service's network allow-list (`flynnosd install`).
