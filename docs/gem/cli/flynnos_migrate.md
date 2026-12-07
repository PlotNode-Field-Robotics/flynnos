---
id: flynnos migrate
kind: cli
summary: flynnos migrate [--flynnosd FILE] [--portal FILE] [--out FILE] [--force]
spec_hash: eacff04d52f03440
---

# flynnos migrate

Reads today's files into a starting flynnos.toml: ARCADE's flynnosd.toml and the Mac's PORTAL flynnos.toml. Each key goes to its place, and the result is checked before it is shown.

```
flynnos migrate --flynnosd /etc/flynnos/flynnosd.toml --portal ~/.config/flynnos/flynnos.toml --out flynnos.toml
flynnos migrate --portal old.toml            # print only the PORTAL part
```

With both files it adds `[machine.arcade]` and `[machine.mac]`, so each machine writes only its own file. Run `flynnos apply --dry-run` next: it should show no changes. Comments from the old files do not carry over. It does not yet read the ssh keys file, the Claude desktop JSON or the service unit.
