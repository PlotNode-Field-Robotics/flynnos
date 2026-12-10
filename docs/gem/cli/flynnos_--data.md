---
id: flynnos --data
kind: cli
summary: flynnos flag --data
spec_hash: c1672dac3d222308
---

# flynnos --data

For `flynnos bridge keyline`: the ledger file named in the forced command (`flynnos-mcp --data FILE`). Default `/var/lib/flynnos/disc.seg`. It may hold only letters, digits and `. _ , / : -` (sshd runs the command through a shell).

```sh
flynnos bridge keyline desk-a ./desk-a.pub --data /srv/flynnos/disc.seg
```

Why: the install path differs between machines; the line must name the real one.
