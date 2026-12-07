---
id: flynnos.service
kind: config-key
summary: flynnos config key `service`
spec_hash: 63b665082bf60c78
---

# flynnos.service

What ARCADE's flynnosd.toml holds, as one table: `data_dir`, `[service.log]`, `[service.health]`, `[service.store]`, `[service.remote]` and `[service.ssh]`. Each key inside means exactly what it means in flynnosd.toml (see the `flynnosd.*` pages). The time zone is not here: it is `[home] time_zone`; devices are `[[device]]`.

```toml
[service.log]
level = "debug"
```

An unknown key is an error that names it.
