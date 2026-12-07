---
id: flynnos --expect
kind: cli
summary: flynnos flag --expect
spec_hash: 00983aee54cadf6c
---

# flynnos --expect

Apply only if the plan hash is exactly this: the 16 characters the preview printed after `plan`. If the files on disk or in flynnos.toml changed since the preview, nothing is written.

```
flynnos apply --dry-run          # prints: machine arcade  plan 7b2e91c4d05fa3e8
flynnos apply --yes --expect 7b2e91c4d05fa3e8
```
