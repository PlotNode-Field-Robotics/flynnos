---
id: flynnos --restart
kind: cli
summary: flynnos flag --restart
spec_hash: c3128ca6d4489f9f
---

# flynnos --restart

For `flynnos apply` and `flynnos rollback`: after the files are written, restart `flynnosd.service` (only if its file was written). Without it nothing restarts; the preview says which lines need a restart, and you choose when.

```
flynnos apply --yes --why "raise log level" --restart
```

Not allowed together with `--try`, because a `--try` that goes back by itself would leave the service running the wrong setup. If the restart fails the change stays applied and the command says so.
