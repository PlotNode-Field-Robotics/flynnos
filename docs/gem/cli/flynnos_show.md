---
id: flynnos show
kind: cli
summary: flynnos show [--machine NAME]
spec_hash: f1756a148f1e9bbe
---

# flynnos show

Prints the files flynnos.toml generates for one machine, after the per-machine overrides are merged in. Use it to see the final answer without writing anything.

```
flynnos show --machine arcade
flynnos show --machine mac
```

Each file starts with a comment saying it is generated and should not be edited by hand.
