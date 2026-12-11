---
id: resolver.address6
kind: config-key
summary: resolver config key `address6`
spec_hash: 45bdf58c0f6fc887
---

# resolver.address6

`[resolver] address6` is an optional IPv6 address for the AAAA record of every listed name.

```toml
[resolver]
address6 = "2001:db8::10"
```

Without it, an AAAA query for a listed name gets an empty `NOERROR` answer ("no such record type"), and the client uses the IPv4 address.

Why: set it only if ARCADE is reachable on that IPv6 address from the LAN; a wrong address would send IPv6-preferring devices nowhere.
