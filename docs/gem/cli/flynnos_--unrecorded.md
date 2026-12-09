---
id: flynnos --unrecorded
kind: cli
summary: flynnos flag --unrecorded
spec_hash: 8ca61852ef55c278
---

# flynnos --unrecorded

Make a change without the ledger record. For bootstrap only, when flynnosd is not running yet so there is no ledger to record in. The reason is stored with the prefix `UNRECORDED:` so it stands out in `flynnos gen list`.

```
flynnos apply --yes --why "first setup" --unrecorded
```

Normal changes are recorded first and are refused if the record fails (RL-47).

It is refused while the ledger service answers (then there is no reason to skip the record), and it needs `--yes` as well. It only matters where recording is required: as root on Linux, or when a file under /etc/flynnos is involved.
