---
id: flynnosd.device[].native.mcp
kind: config-key
summary: flynnosd config key `device[].native.mcp`
spec_hash: 303c2d523cae90ed
---

# flynnosd.device[].native.mcp

`[device.native] mcp` is the path of the device's MCP endpoint on its native door, for example `/api/mcp`.

```toml
mcp = "/api/mcp"
```

FlynnOS speaks to the device through it and marks everything the device answers as untrusted data.
