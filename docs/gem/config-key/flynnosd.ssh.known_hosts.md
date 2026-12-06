---
id: flynnosd.ssh.known_hosts
kind: config-key
summary: flynnosd config key `ssh.known_hosts`
spec_hash: 83a7d3689b53db6a
---

# flynnosd.ssh.known_hosts

`[ssh] known_hosts` is the one file of trusted host keys ssh checks (strict host key checking; nothing from your own `~/.ssh` is used). Default `<data>/secrets/known_hosts`.

```toml
[ssh]
known_hosts = "/var/lib/flynnos/secrets/known_hosts"
```

Add a host's key with `ssh-keyscan` after you have confirmed its fingerprint another way.
