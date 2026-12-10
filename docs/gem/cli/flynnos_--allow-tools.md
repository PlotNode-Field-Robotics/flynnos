---
id: flynnos --allow-tools
kind: cli
summary: flynnos flag --allow-tools
spec_hash: eaf2d021ecbc766e
---

# flynnos --allow-tools

For `flynnos bridge keyline`: make a narrow door. The list is passed on as `--allow-tools` in the forced command (see `flynnos-mcp --allow-tools`); the line still starts with `restrict`.

```sh
flynnos bridge keyline copy-notify ./notify.pub --read-only false --allow-tools brief,comment
```

Why: a leaked key of a narrow door can do only what its list allows.
