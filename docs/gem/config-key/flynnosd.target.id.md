---
id: flynnosd.target[].id
kind: config-key
summary: flynnosd config key `target[].id`
spec_hash: 85967d1125f35251
---

# flynnosd.target[].id

`[[target]] id` names a thing that is checked for Up: lower-case words, shown in `get @health/<id>`.

```toml
[[target]]
id = "ha-yellow"
enabled = true
```

Required and unique. FlynnOS ships example targets (arcade, ha-yellow, macbook-a, macbook-b, nuc, solar-pi, pikvm), all switched off; a `[[target]]` with the same id replaces the example, so `enabled = true` is enough to turn one on.
