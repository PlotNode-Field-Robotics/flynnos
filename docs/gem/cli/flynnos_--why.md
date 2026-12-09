---
id: flynnos --why
kind: cli
summary: flynnos flag --why
spec_hash: ed60b1a4f9f6389f
---

# flynnos --why

The reason, recorded with the generation, shown by `flynnos gen list`, and written into the ledger record of the change. One short sentence is enough. A recorded change (apply or rollback on ARCADE, config migrate) is refused without it.

```
flynnos apply --yes --why "move the health port"
```
