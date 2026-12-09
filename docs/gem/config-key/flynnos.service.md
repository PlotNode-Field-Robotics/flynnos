---
id: flynnos.service
kind: config-key
summary: flynnos config key `service`
spec_hash: d218d86d30add602
---

# flynnos.service

What ARCADE's flynnosd.toml holds, as one table: `data_dir`, `[service.log]`, `[service.health]`, `[service.store]`, `[service.remote]` (with `[[service.remote.client]]`), `[service.portal]`, `[service.ssh]`, `[service.ha_export]` (the Home Assistant status publisher, off by default), `[service.sextant]` (with `[service.sextant.ssh_keys]`), `[service.records]`, `[service.up]` and `[[service.target]]` (the Up checker and its targets). Whatever flynnosd reads is carried here as it is, so `flynnos config migrate` moves a live file whole. Each key inside means exactly what it means in flynnosd.toml (see the `flynnosd.*` pages). The time zone is not here: it is `[home] time_zone`; devices are `[[device]]`.

```toml
[service.log]
level = "debug"
```

A key flynnosd does not read is an error that names it, raised by flynnosd's own parser when the file is checked. A value that looks like a secret is refused and never printed.
