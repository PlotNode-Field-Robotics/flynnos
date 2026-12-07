---
id: flynnos --machine
kind: cli
summary: flynnos flag --machine
spec_hash: b8b7567e85c8a110
---

# flynnos --machine

Which machine to resolve the file for, so its `[machine.NAME]` overrides apply. Default: `$FLYNNOS_MACHINE`, else `mac` on macOS and `arcade` on Linux.

```
flynnos show --machine arcade
```

If the file declares machines, a name that is not one of them is an error, so a typo cannot quietly give you the base.
