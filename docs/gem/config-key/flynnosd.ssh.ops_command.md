---
id: flynnosd.ssh.ops_command
kind: config-key
summary: flynnosd config key `ssh.ops_command`
spec_hash: 031206ff968f258e
---

# flynnosd.ssh.ops_command

`[ssh] ops_command` is the forced command put into `-ops` certificates: the runner on the managed host that only runs a fixed list of verbs (status, disk usage, restart a service, ...). Default `/usr/local/bin/flynnos-run ops`.

```toml
[ssh]
ops_command = "/usr/local/bin/flynnos-run ops"
```

One setting for the whole box; every host installs the runner (`scripts/flynnos-run`) at that path.
