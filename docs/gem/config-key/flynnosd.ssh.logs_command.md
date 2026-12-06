---
id: flynnosd.ssh.logs_command
kind: config-key
summary: flynnosd config key `ssh.logs_command`
spec_hash: f740c8f5ea77ab12
---

# flynnosd.ssh.logs_command

`[ssh] logs_command` is the forced command put into `-logs` certificates, the read-only log reader on the managed host. Default `/usr/local/bin/flynnos-run logs`.

```toml
[ssh]
logs_command = "/usr/local/bin/flynnos-run logs"
```

A separate certificate for logs means that reading logs can never be turned into running an op.
