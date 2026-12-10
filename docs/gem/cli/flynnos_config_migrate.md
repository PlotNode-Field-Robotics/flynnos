---
id: flynnos config migrate
kind: cli
summary: flynnos config migrate [--flynnosd FILE] [--out FILE] [--why TEXT] [--undo] [--dry-run] [--unrecorded] [--ledger-data DIR]
spec_hash: bd0f1de13eb9f568
---

# flynnos config migrate

On ARCADE: makes `/etc/flynnos/flynnos.toml` from the live `/etc/flynnos/flynnosd.toml`, so config changes can go through `flynnos apply` instead of hand edits. The old file is left exactly as it is and a copy is kept as `flynnosd.toml.pre-migrate`. Before anything is written it checks the round trip: the new file must generate the same flynnosd.toml, setting for setting.

```
flynnos config migrate --dry-run        # print the new file and the round-trip check, change nothing
sudo flynnos config migrate --why "move ARCADE to flynnos.toml"
flynnos apply --dry-run                 # should say: no changes
sudo flynnos config migrate --undo --why "put it back"
```

The migration is one recorded change in the ledger (who and why); if the record fails, nothing is written. The new file declares `[machine.arcade]` so this machine generates only flynnosd.toml. Secrets are never copied as values: the file only names them. Comments in the old file do not carry over.
