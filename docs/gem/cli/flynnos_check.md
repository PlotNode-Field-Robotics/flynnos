---
id: flynnos check
kind: cli
summary: flynnos check
spec_hash: ab70725db074a45c
---

# flynnos check

Checks flynnos.toml for the base and for every machine in it, against the same code that will read the generated files. A typo, an unknown key or a secret-looking value is an error with its place.

```
flynnos check
flynnos check --config ~/.config/flynnos/flynnos.toml
```

Exit 1 when the file is refused. Run it before committing a change to the file; apply runs it again anyway.
