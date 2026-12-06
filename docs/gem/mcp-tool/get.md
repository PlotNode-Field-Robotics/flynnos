---
id: get
kind: mcp-tool
summary: Get items by id (several at once)
spec_hash: 2ef959241dcd254c
---

# get

Reads items, registries and device state by id, several at once.

```
get {"ids": ["T-12", "@devices", "@device/nuc/ops"]}
```

New in this change: `@devices` and `@device/<id>` (with `/ops` and `/ops/<op>`) read the device hub. They need the `devices:read` scope and never contact a device.
