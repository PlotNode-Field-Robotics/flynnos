---
id: flynnosd.records.import_agents
kind: config-key
summary: flynnosd config key `records.import_agents`
spec_hash: 143636d340e7b46a
---

# flynnosd.records.import_agents

`[records] import_agents` lists the agents allowed to update imported legacy decisions (the importer's agent name). Same name rules as `[sextant] principals`. Default `["copy"]`. Today the rules pack does not read it yet; it is the value the legacy-decision rule will use.

```toml
[records]
import_agents = ["copy"]
```
