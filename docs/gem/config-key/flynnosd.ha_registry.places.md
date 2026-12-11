---
id: flynnosd.ha_registry.places
kind: config-key
summary: flynnosd config key `ha_registry.places`
spec_hash: d5feaf7e77891846
---

# flynnosd.ha_registry.places

Whether to import Home Assistant's floors and areas as FlynnOS places, once. Default true.

Example:

```toml
[ha_registry]
places = false
```

A floor becomes a place of type `area`, an area a `room` inside its floor. A place you already have with the same name in the same spot is adopted, not doubled. Each place made or adopted carries `ha_id`; once any place has one, the import never runs again, so FlynnOS is the source afterward. Nothing is written to Home Assistant.

Why: Your places are yours to arrange. Home Assistant gives a first draft, then gets out of the way.
