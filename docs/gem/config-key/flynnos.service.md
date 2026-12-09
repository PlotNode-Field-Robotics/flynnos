---
id: flynnos.service
kind: config-key
summary: flynnos config key `service`
spec_hash: e88536ad5c3179b3
---

# flynnos.service

What ARCADE's flynnosd.toml holds, as one table: `data_dir`, `[service.log]`, `[service.health]`, `[service.store]`, `[service.remote]`, `[service.ssh]` and `[service.sextant]`. Each key inside means exactly what it means in flynnosd.toml (see the `flynnosd.*` pages). The time zone is not here: it is `[home] time_zone`; devices are `[[device]]`.

```toml
[service.log]
level = "debug"
```

An unknown key is an error that names it.
