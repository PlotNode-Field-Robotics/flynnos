---
id: flynnos --no-limits
kind: cli
summary: flynnos flag --no-limits
spec_hash: 88a52487a49041ac
---

# flynnos --no-limits

For `flynnos bridge keyline`: do not read the service config (flynnosd.toml). Without this flag the command refuses when that file cannot be read or parsed, so a missing config never turns into a silent default. With it, `--from` is required (and `--expires` for a `--worker` key), since there is no `[ssh] allowed_from` to fall back on and no list to check `--from` against.

```sh
flynnos bridge keyline desk-a ./desk-a.pub --no-limits --from 192.0.2.0/24
```

Why: the generator must never quietly print a line with limits it did not check (FT-191).
