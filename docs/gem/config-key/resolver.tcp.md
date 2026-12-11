---
id: resolver.tcp
kind: config-key
summary: resolver config key `tcp`
spec_hash: 6d7e8f551a0f4a16
---

# resolver.tcp

`[resolver] tcp` says whether the resolver also answers on TCP: true or false, default true.

```toml
[resolver]
tcp = true
```

On TCP it serves 16 connections at once, each for at most 10 seconds and 16 queries, with the same 512-byte packet cap and the same rate limit. Answers are always small, so clients almost never need it; it is on because some do.

Why: a DNS server that cannot answer on TCP is broken by the standard, and the limits keep it cheap.
