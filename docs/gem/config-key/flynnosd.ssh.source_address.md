---
id: flynnosd.ssh.source_address
kind: config-key
summary: flynnosd config key `ssh.source_address`
spec_hash: 41e5beb7c37151a2
---

# flynnosd.ssh.source_address

`[ssh] source_address` is this box's address as the managed hosts see it, comma separated (an address or CIDR). It goes into every certificate as `source-address=`, so a certificate copied off this box is useless from anywhere else.

```toml
[ssh]
source_address = "192.168.1.10"
```

Required before `linux-host` devices work: without it the plugin is off, with a warning, and the box still starts.
