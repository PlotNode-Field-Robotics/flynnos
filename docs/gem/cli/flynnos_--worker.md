---
id: flynnos --worker
kind: cli
summary: flynnos flag --worker
spec_hash: 0ba566f1a34f796d
---

# flynnos --worker

For `flynnos bridge keyline`: mark the key as a worker key. A worker key must end, so the command refuses to print a line unless it has an end date (`--expires`, or `[sextant.ssh_expires]` for that door).

```sh
flynnos bridge keyline runner ./runner.pub --worker --expires 2027-01-31
```

Why: worker keys are the ones most likely to be forgotten on a box (FT-191).
