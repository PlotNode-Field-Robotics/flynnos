---
id: flynnosd.target[].name
kind: config-key
summary: flynnosd config key `target[].name`
spec_hash: 927f24d3dec9d604
---

# flynnosd.target[].name

`[[target]] name` is the short label in the Up list, like `HA Yellow`.

```toml
[[target]]
id = "nas"
name = "NAS"
```

Up to 40 characters. Default: the example's name, else the id.
