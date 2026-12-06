---
id: flynnosd.device[].id
kind: config-key
summary: flynnosd config key `device[].id`
spec_hash: da9ab26ebbed0330
---

# flynnosd.device[].id

`[[device]] id` names a managed device: lower-case words, used in `get @device/<id>`, in plans, and as the ssh principals `<id>-ops` and `<id>-logs`.

```toml
[[device]]
id = "nuc"
plugin = "linux-host"
```

Required and unique. Two entries for one physical host rate-limit separately: give a host one entry.
