---
id: resolver.listen
kind: config-key
summary: resolver config key `listen`
spec_hash: 93519c25747e624a
---

# resolver.listen

`[resolver] listen` is the address and port the offline resolver answers on: ARCADE's LAN address and port 53.

```toml
[resolver]
listen = "192.0.2.10:53"
```

A wildcard (`0.0.0.0`, `::`) is refused, so the resolver answers only on the interface the router is pointed at, and it does not collide with systemd-resolved's stub on `127.0.0.53:53`. Port 53 is below 1024: the systemd unit grants `CAP_NET_BIND_SERVICE` to this one service so it can bind it as an unprivileged user.

Example: reserve ARCADE's LAN address in the router, put it here, and give the router that same address as its custom DNS.

Why: answering only on the LAN address keeps it from being offered anywhere else, and the capability stays narrow.
