---
id: flynnos --from
kind: cli
summary: flynnos flag --from
spec_hash: 5d4d01fab0276ba3
---

# flynnos --from

For `flynnos bridge keyline`: the addresses the key may be used from, comma separated (addresses, CIDR blocks or host patterns). They become the line's `from="..."`. Without it, all of `[ssh] allowed_from` is used; each one given must sit inside that list.

```sh
flynnos bridge keyline desk-a ./desk-a.pub --from 192.0.2.0/24
flynnos bridge keyline desk-a ./desk-a.pub --from 192.0.2.10,203.0.113.0/24
```

Why: a stolen key should work only from the home networks (FT-191). OpenSSH enforces `from=` itself (sshd(8), AUTHORIZED_KEYS FILE FORMAT).
