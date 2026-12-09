---
id: flynnos --out
kind: cli
summary: flynnos flag --out
spec_hash: 3e73206917870e07
---

# flynnos --out

For `flynnos migrate`: write the new flynnos.toml here instead of printing it. Refuses to replace a file unless you add `--force`. For `flynnos config migrate` the default is the flynnos.toml next to flynnosd.toml, and an existing file is never replaced.
