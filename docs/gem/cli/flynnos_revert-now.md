---
id: flynnos revert-now
kind: cli
summary: flynnos revert-now
spec_hash: e0a673256177d8f8
---

# flynnos revert-now

Aborts a waiting `--try` and goes back right now to the generation before it, recorded as a new `revert` generation. Use it when you see the change is wrong and do not want to wait out the timer.

```
flynnos apply --yes --try 300
flynnos revert-now
```

Anything the revert replaces (your flynnos.toml, a hand-edited generated file) is copied into the state dir's `saved` folder first, and the command prints where.
