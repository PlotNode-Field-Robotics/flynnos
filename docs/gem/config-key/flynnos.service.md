---
id: flynnos.service
kind: config-key
summary: flynnos config key `service`
spec_hash: 94af935c1f8e6162
---

# flynnos.service

What ARCADE's flynnosd.toml holds, as one table: `data_dir`, `[service.log]`, `[service.health]`, `[service.store]`, `[service.remote]`, `[service.ssh]`, `[service.sextant]`, `[service.records]` and `[service.ha_export]` (the Home Assistant status publisher, off by default). Each key inside means exactly what it means in flynnosd.toml (see the `flynnosd.*` pages). The time zone is not here: it is `[home] time_zone`; devices are `[[device]]`.

```toml
[service.log]
level = "debug"
```

An unknown key is an error that names it.
