---
id: flynnosd.sextant.gate
kind: config-key
summary: flynnosd config key `sextant.gate`
spec_hash: 370587e1aa868179
---

# flynnosd.sextant.gate

`[sextant] gate` is the freshness gate: `off`, `warn` or `enforce`. Default `warn`: a write made without a current orientation goes through, and the footer says so. `enforce` refuses it with a retry that carries the briefing. The default is never `enforce`; turning it on is the owner's switch. A change needs a restart.

```toml
[sextant]
gate = "warn"
```
