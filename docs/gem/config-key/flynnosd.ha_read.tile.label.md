---
id: flynnosd.ha_read.tile[].label
kind: config-key
summary: flynnosd config key `ha_read.tile[].label`
spec_hash: 0739c1c91637d96c
---

# flynnosd.ha_read.tile[].label

The title the Portal shows on a tile. It defaults to the tile's id.

Example:

```toml
[[ha_read.tile]]
id = "power"
label = "Power"
```

Up to 40 characters, no control characters.

Why: The id is for machines; the label is the word you want to read at a glance.
