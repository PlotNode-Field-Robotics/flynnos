---
id: flynnos --exe
kind: cli
summary: flynnos flag --exe
spec_hash: 06b57b091ea8764d
---

# flynnos --exe

For `flynnos bridge keyline`: the `flynnos-mcp` program named in the forced command. Default `/usr/local/bin/flynnos-mcp`. It must not hold spaces, quotes or backslashes.

```sh
flynnos bridge keyline desk-a ./desk-a.pub --exe /opt/flynnos/bin/flynnos-mcp
```

Why: the install path differs between machines; the line must name the real one.
