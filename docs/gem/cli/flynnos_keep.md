---
id: flynnos keep
kind: cli
summary: flynnos keep
spec_hash: aabaa7596486228b
---

# flynnos keep

Keeps a change made with `--try`, before its time runs out. After that the safety net is gone and the change is just the current generation.

```
flynnos apply --yes --try 120
flynnos keep
```

If the time already ran out, `keep` says so and the setup has gone back.
