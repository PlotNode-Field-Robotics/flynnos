---
id: flynnos apply
kind: cli
summary: flynnos apply [--dry-run] [--yes] [--try SECS] [--expect HASH] [--why TEXT]
spec_hash: d62ce5b70844d04d
---

# flynnos apply

Shows what flynnos.toml would change on this machine, then (after you say yes) records the change in the ledger, writes the generated files and records a new numbered generation.

```
flynnos apply --dry-run                 # look only
sudo flynnos apply --yes --why "raise log level"
sudo flynnos apply --yes --why "raise log level" --restart
flynnos apply --try 120                 # go back by itself unless you run `flynnos keep`
```

Each preview line is marked LIVE, RELOAD, RESTART or NEEDS-YES, so you know what the change needs before it happens. On a machine that runs flynnosd (ARCADE) the change is first recorded through the ledger with who and why (`--why` is required); if that record fails, nothing is written. Each changed file is written atomically (temp file, then rename), keeps its mode and owner, and the old one stays beside it as `flynnosd.toml.prev`. A config the service itself would refuse is refused before anything is touched. Files are all-or-nothing: if one write fails the others are put back. Nothing restarts unless you add `--restart`. Without a terminal it never guesses: it prints the preview and asks you to pass `--yes`. Nothing in the data dir is ever touched. Setting values never go into the ledger, only their names.
