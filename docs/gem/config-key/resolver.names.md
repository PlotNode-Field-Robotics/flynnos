---
id: resolver.names
kind: config-key
summary: resolver config key `names`
spec_hash: 1b4e020ae1ad4e2a
---

# resolver.names

`[resolver] names` lists the host names the resolver answers: the Portal's own names.

```toml
[resolver]
names = ["portal.example.test", "files.example.test"]
```

One to eight names, each with at least two labels of letters, digits and dashes; no wildcard and no trailing dot. They are compared without regard to case and must match exactly, so `sub.portal.example.test` is not answered. Every other name, for any record type, gets `REFUSED`; a record type it holds nothing for (TXT, MX, HTTPS) on a listed name gets an empty `NOERROR` answer, so clients do not stall.

Why: the resolver is not a recursive resolver and never forwards, so the list is the whole of what it can ever say.
