---
id: flynnos apply
kind: cli
summary: flynnos apply [--dry-run] [--yes] [--try SECS] [--expect HASH] [--why TEXT]
spec_hash: 6047bd547abd4ac5
---

# flynnos apply

Shows what flynnos.toml would change on this machine, then (after you say yes) writes the generated files and records a new numbered generation.

```
flynnos apply --dry-run                 # look only
flynnos apply --yes --why "raise log level"
flynnos apply --try 120                 # go back by itself unless you run `flynnos keep`
```

Each preview line is marked LIVE, RELOAD, RESTART or NEEDS-YES, so you know what the change needs before it happens. Files are written all-or-nothing: if one write fails the others are put back. Without a terminal it never guesses: it prints the preview and asks you to pass `--yes`. Nothing in the data dir is ever touched.
