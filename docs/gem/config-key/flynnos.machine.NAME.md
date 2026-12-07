---
id: flynnos.machine.NAME
kind: config-key
summary: flynnos config key `machine.NAME`
spec_hash: d37b839b6358cb5b
---

# flynnos.machine.NAME

Overrides for one machine, named by you (`arcade`, `mac`, and later `iphone`). It can hold the same sections as the base. The merge rule is one for every key: tables merge deeply, and a value or a list in the machine section replaces the base value (so a `[[machine.NAME.device]]` list replaces the whole device list). No conditionals, no templates.

```toml
[machine.arcade.service.log]
level = "debug"
```

A machine name is lower-case letters, digits and `-`. Once the file declares machines, resolving for an unknown one is an error.
