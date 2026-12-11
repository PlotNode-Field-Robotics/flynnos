---
id: resolver.rate_per_s
kind: config-key
summary: resolver config key `rate_per_s`
spec_hash: 470f55811b57eeab
---

# resolver.rate_per_s

`[resolver] rate_per_s` is how many queries a second one source address may send: 1 to 1000, default 20.

```toml
[resolver]
rate_per_s = 20
burst = 40
```

A source over its rate gets no answer at all (silence cannot be turned into a flood at someone else). IPv6 sources count by their /64. The table of sources is capped at 4096; when it is full, new sources share one bucket.

Why: nothing outside the LAN should reach this, but a device gone wrong inside it should not be able to keep ARCADE busy.
