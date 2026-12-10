---
id: flynnos --allow-ops
kind: cli
summary: flynnos flag --allow-ops
spec_hash: 012213bbb72a1476
---

# flynnos --allow-ops

For `flynnos bridge keyline`: with `--allow-tools`, the op kinds `plan` and `apply` may carry, passed on as `--allow-ops` in the forced command. Refused without `--allow-tools`.

```sh
flynnos bridge keyline desk-b ./desk-b.pub --allow-tools get,plan,apply --allow-ops link
```

It may hold only letters, digits and `. _ , / : -` (sshd runs the command through a shell).

Why: see `flynnos-mcp --allow-ops`; the generator only writes it into the line.
