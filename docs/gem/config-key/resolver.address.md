---
id: resolver.address
kind: config-key
summary: resolver config key `address`
spec_hash: fb44184544d72006
---

# resolver.address

`[resolver] address` is the IPv4 address every listed name points to: ARCADE's LAN address.

```toml
[resolver]
address = "192.0.2.10"
```

It is the A record in each answer, with the authority flag set and the `ttl_s` time to live. Reserve the address in the router so it never changes.

Why: this is the whole point of the resolver, the Portal's name resolving to ARCADE at home while the internet is out.
