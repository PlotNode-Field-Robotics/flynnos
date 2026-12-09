---
id: flynnosd.target[].host
kind: config-key
summary: flynnosd config key `target[].host`
spec_hash: 7a0b5dec35f94ad1
---

# flynnosd.target[].host

`[[target]] host` is the host name or address that is connected to.

```toml
[[target]]
id = "nas"
host = "nas.local"
port = 445
```

No leading `-`, spaces or `@`. If the target names a `device`, the host comes from that device's URL or ssh host; an example target has its own.
