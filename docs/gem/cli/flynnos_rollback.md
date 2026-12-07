---
id: flynnos rollback
kind: cli
summary: flynnos rollback [N] [--yes] [--try SECS] [--why TEXT]
spec_hash: 6ef956686de18a13
---

# flynnos rollback

Puts an earlier generation back. The old generation's flynnos.toml and generated files are written again and recorded as a new generation, so history is never erased. Only setup goes back, never data.

```
flynnos rollback            # the generation before the current one
flynnos rollback 4 --yes --why "the new theme broke the layout"
flynnos rollback 4 --dry-run
```

It previews first, like apply. The flynnos.toml you had is copied into the state dir's `saved` folder before it is replaced, so unapplied edits are not lost. A generation made for another machine is refused.
