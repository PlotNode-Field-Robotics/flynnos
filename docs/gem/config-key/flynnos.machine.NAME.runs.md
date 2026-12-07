---
id: flynnos.machine.NAME.runs
kind: config-key
summary: flynnos config key `machine.NAME.runs`
spec_hash: fe9b1fffe2d3fb09
---

# flynnos.machine.NAME.runs

Which files this machine generates: a list of `flynnosd` and `portal`. The default is both. ARCADE normally runs only `flynnosd` and the Mac only `portal`, so each writes only its own file.

```toml
[machine.mac]
runs = ["portal"]
```
