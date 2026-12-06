---
id: flynnosd.ssh.run_dir
kind: config-key
summary: flynnosd config key `ssh.run_dir`
spec_hash: 1cbee0d61245a580
---

# flynnosd.ssh.run_dir

`[ssh] run_dir` is a private directory for ssh connection sockets and the short-lived keys. Default `/run/flynnos`, which the systemd unit creates (`RuntimeDirectory=flynnos`).

```toml
[ssh]
run_dir = "/run/flynnos"
```

It must be an absolute path under 70 characters (a socket path limit) and must not be inside the data dir, which is exported, unless it is under `secrets/`. Checked with real paths, so `..` and symlinks do not get around it.
