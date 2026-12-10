---
id: flynnos --read-only
kind: cli
summary: flynnos flag --read-only
spec_hash: 0ecc3b7f92593392
---

# flynnos --read-only

For `flynnos bridge keyline`: `true` or `false`, written as `--read-only` in the line's forced command. Without it the forced command has no `--read-only` and the door's default applies.

```sh
flynnos bridge keyline copy ./copy.pub --read-only true
```

Why: the door's read-only setting is fixed in the forced command, so it belongs in the generated line.
