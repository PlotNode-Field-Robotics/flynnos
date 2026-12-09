---
id: flynnosd.target[].asset
kind: config-key
summary: flynnosd config key `target[].asset`
spec_hash: 15052537f69a021a
---

# flynnosd.target[].asset

`[[target]] asset` pins the target to an existing asset (like `AS-12`) instead of the one FlynnOS makes for it.

```toml
[[target]]
id = "nuc"
asset = "AS-12"
```

By default the first time a target answers, an unconfirmed asset is made and gets "last seen" (`import.seen_at`) and a `health` reading for each change. With a pin, the asset gets `last-seen` and `health` text readings instead.
