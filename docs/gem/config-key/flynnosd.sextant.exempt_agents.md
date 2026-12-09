---
id: flynnosd.sextant.exempt_agents
kind: config-key
summary: flynnosd config key `sextant.exempt_agents`
spec_hash: 7a512b1aecafc3e2
---

# flynnosd.sextant.exempt_agents

`[sextant] exempt_agents` lists agents the freshness gate never refuses. Same name rules as `principals`. Default none.

```toml
[sextant]
exempt_agents = ["runner"]
```
