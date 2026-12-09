---
id: flynnosd.target[].port
kind: config-key
summary: flynnosd config key `target[].port`
spec_hash: 90023ae975f5b95c
---

# flynnosd.target[].port

`[[target]] port` is the TCP port that must answer for the target to be reachable.

```toml
[[target]]
id = "ha-yellow"
port = 8123
```

1 to 65535. A port that answers is the proof; the time it takes is the latency shown. Default from the device's URL (80 or 443 when none is written) or its ssh port.
