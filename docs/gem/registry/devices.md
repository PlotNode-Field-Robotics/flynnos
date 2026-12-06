---
id: @devices
kind: registry
summary: `get` registry @devices
spec_hash: abd5bf269fecb8df
---

# @devices

`get @devices` lists the devices this box manages: id, plugin, which doors are configured and whether each is reachable in principle. It needs the `devices:read` scope.

```
get {"ids": ["@devices"]}
```

Why: the first thing to ask before touching a device. It reads only configuration; it never contacts a device. Device text it carries is marked as untrusted data.
