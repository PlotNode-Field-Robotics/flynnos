---
id: flynnosd.records.import_agents
kind: config-key
summary: flynnosd config key `records.import_agents`
spec_hash: b6e3347405eeb2c4
---

# flynnosd.records.import_agents

`[records] import_agents` lists the agents allowed to update imported legacy decisions (the importer's agent name). Same name rules as `[sextant] principals`. Default `["copy", "importer"]`. The records rules (RC-009, RC-014) read it at start: only these agents may bring in a newer import of a record. A change needs a restart.

```toml
[records]
import_agents = ["copy", "importer"]
```
