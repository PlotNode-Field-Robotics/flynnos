---
id: flynnos --ledger-data
kind: cli
summary: flynnos flag --ledger-data
spec_hash: 942fc853bbb09181
---

# flynnos --ledger-data

For a recorded change: the ledger's data folder, where the record is sent. You almost never need it: the default is `data_dir` in the flynnosd.toml that is running now, else the platform default.

```
flynnos apply --yes --why "x" --ledger-data /var/lib/flynnos
```
