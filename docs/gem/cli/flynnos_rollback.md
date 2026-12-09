---
id: flynnos rollback
kind: cli
summary: flynnos rollback [N] [--yes] [--try SECS] [--why TEXT]
spec_hash: 45c857e3f7c5163a
---

# flynnos rollback

Puts an earlier generation back. The old generation's flynnos.toml and generated files are written again and recorded as a new generation, so history is never erased. Only setup goes back, never data.

```
flynnos rollback            # the generation before the current one
flynnos rollback 4 --yes --why "the new theme broke the layout"
flynnos rollback 4 --dry-run
```

It previews first, like apply, and on ARCADE it is recorded in the ledger first and needs `--why` (no record, no write). The flynnos.toml you had is copied into the state dir's `saved` folder before it is replaced, so unapplied edits are not lost, and each replaced file stays beside itself as `.prev`. A generation made for another machine is refused. `--restart` restarts flynnosd afterwards.
