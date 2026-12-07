---
id: system
kind: ui-lens
summary: UI lens `system`
spec_hash: 7c0fe2ac1b25ff9d
---

# system

The SYSTEM · ARCADE panel (RECOGNIZER): a health check of the box FlynnOS runs on. CPU, memory, disk and temperature as bars, then power, failed services, clock, network and uptime. Readings the box cannot give show as an ellipsis, never as a made-up value, and a dropped link keeps the last reading up with a warning.

```
s        focus it          z        give it the whole screen          esc      back
```

Its data is one cheap read of `@system`, every few seconds. See `@system` for every field.

Why: one glance should say whether the box is well before you trust anything it tells you.
